//! Asks agents for the decisions they would make, without the code, and lines
//! those up. Agents word one question in many ways, so a split or an agreement
//! is claimed only where two of them named the question alike.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::amount::WORDS;
use crate::split::{Assumption, Decision, Nature, Raised, Reading, UNRAISED, nature, said, spread};

/// Topics to file a decision under, with names to reuse so that agents meet.
const TOPICS: &[(&str, &str)] = &[
    ("limit", "max attempts, max size, max count"),
    ("timing", "base delay, backoff, jitter, max delay, timeout, duration"),
    ("trigger", "retried errors, matching cases, excluded cases"),
    ("failure", "final failure, invalid input, partial failure"),
    ("interface", "options, function name, defaults"),
    ("output", "return value, format, message, rounding"),
    ("state", "storage, scope, reset, concurrency"),
    ("security", "access, secrets, enumeration"),
    ("compatibility", "existing behavior, migration"),
    ("dependencies", "new dependency"),
    ("placement", "code location"),
    ("tests", "tests"),
    ("logging", "logging"),
    ("other", "anything else"),
];

/// The user's prompt, wrapped to ask for decisions and nothing else.
pub fn instruction(prompt: &str) -> String {
    let topics: String = TOPICS.iter().map(|(topic, keys)| format!("- {topic}: {keys}\n")).collect();
    format!(
        "Do not do the task below. Write no code, change no file, start no other agent and do not run `unsaid`. \
Only state the decisions you would make while doing it that the task leaves open. \
Read the few files you need first; what the task or the existing code already settles is not open.\n\n\
<task>\n{prompt}\n</task>\n\n\
Answer with one JSON object and nothing else, in this shape:\n\
{{\"decisions\": [{{\"topic\": TOPIC, \"key\": KEY, \"answer\": ANSWER}}, ...]}}\n\n\
- At most 12 decisions, the most consequential first. Leave out what nobody would argue about.\n\
- One decision per entry: a number of attempts and a delay are two.\n\
- ANSWER is the value you would choose, as short as it goes: a number with its unit, yes, no, none, or a few words. No reasons, no brackets, nothing about what you would not do.\n\
- TOPIC is one of the topics below. KEY names the question in one to three plain words; use a name listed here whenever one fits, exactly as written.\n\n\
{topics}"
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub topic: String,
    pub key: String,
    pub answer: String,
}

/// What one attempt said it would do, the most consequential first.
pub struct Answer {
    pub name: String,
    pub agent: String,
    pub choices: Vec<Choice>,
}

/// The last list of decisions in an agent's output, whatever is around it.
pub fn choices(output: &str) -> Option<Vec<Choice>> {
    let mut found = None;
    let mut at = 0;
    while let Some(start) = output[at..].find('{').map(|next| at + next) {
        let mut values = serde_json::Deserializer::from_str(&output[start..]).into_iter::<Value>();
        at = start + 1;
        if let Some(Ok(value)) = values.next()
            && let Some(list) = value["decisions"].as_array()
        {
            at = start + values.byte_offset();
            let read: Vec<Choice> = list.iter().filter_map(choice).collect();
            // Entries in some other shape are not an answer of "nothing is open".
            if list.is_empty() || !read.is_empty() {
                found = Some(read);
            }
        }
    }
    found
}

fn choice(entry: &Value) -> Option<Choice> {
    let text = |name: &str| match &entry[name] {
        Value::String(text) => Some(text.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|text| !text.is_empty()),
        Value::Bool(yes) => Some(if *yes { "yes" } else { "no" }.to_owned()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    };
    let topic = text("topic").map(|topic| topic.to_lowercase()).filter(|topic| TOPICS.iter().any(|(known, _)| known == topic));
    Some(Choice { topic: topic.unwrap_or_else(|| "other".into()), key: text("key")?.replace(['_', '-'], " ").to_lowercase(), answer: text("answer")? })
}

static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(\d[\d_,]*(?:\.\d+)?)(?:\s*(ms|milliseconds?|s|secs?|seconds?|m|mins?|minutes?|h|hours?|days?)\b|([a-z]\w*))?|[a-z][\w']*").expect("a valid pattern")
});

static WRITTEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"\b(?:{})\b", WORDS.join("|"))).expect("a valid pattern"));

/// Words that carry meaning, in one spelling: `three` is `3`, and durations
/// become milliseconds.
fn words(text: &str) -> BTreeSet<String> {
    let text = text.to_lowercase();
    let text = WRITTEN.replace_all(&text, |hit: &regex::Captures| WORDS.iter().position(|word| *word == &hit[0]).unwrap_or_default().to_string());
    TOKEN
        .captures_iter(&text)
        .filter_map(|hit| {
            let Some(number) = hit.get(1).filter(|_| hit.get(3).is_none()) else { return word(&hit[0]) };
            let number: f64 = number.as_str().replace(['_', ','], "").parse().ok()?;
            let Some(unit) = hit.get(2) else { return Some(number.to_string()) };
            let size = match unit.as_str() {
                "ms" => 1.0,
                unit if unit.starts_with("milli") => 1.0,
                unit if unit.starts_with('s') => 1000.0,
                unit if unit.starts_with('m') => 60_000.0,
                unit if unit.starts_with('h') => 3_600_000.0,
                _ => 86_400_000.0,
            };
            Some(format!("{}ms", number * size))
        })
        .collect()
}

fn word(text: &str) -> Option<String> {
    let single = match text {
        "a" | "an" | "the" | "of" | "for" | "to" | "on" | "in" | "and" | "is" | "are" | "strategy" | "policy" => return None,
        _ if text.ends_with("ies") && text.len() > 4 => format!("{}y", &text[..text.len() - 3]),
        _ if text.ends_with('s') && !text.ends_with("ss") && text.len() > 3 => text[..text.len() - 1].to_owned(),
        _ => text.to_owned(),
    };
    Some(match single.as_str() {
        "maximum" | "count" | "number" | "limit" | "cap" => "max".into(),
        "minimum" => "min".into(),
        "initial" => "base".into(),
        "error" | "exception" => "failure".into(),
        "behaviour" => "behavior".into(),
        "true" => "yes".into(),
        "false" | "none" => "no".into(),
        _ => single,
    })
}

/// A key without the words it shares with the prompt: in a prompt about
/// retries, `retry delay` and `delay` are one question.
fn bare(key: &str, prompt: &BTreeSet<String>) -> BTreeSet<String> {
    let all = words(key);
    let own: BTreeSet<String> = all.difference(prompt).cloned().collect();
    if own.is_empty() { all } else { own }
}

/// An answer without the words of its question: `3 retries` to `max retries` is `3`.
fn value(choice: &Choice) -> BTreeSet<String> {
    let all = words(&choice.answer);
    let own: BTreeSet<String> = all.difference(&words(&choice.key)).cloned().collect();
    if own.is_empty() { all } else { own }
}

fn is_number(word: &str) -> bool {
    word.trim_end_matches("ms").parse::<f64>().is_ok()
}

/// Whether two answers rule each other out, rather than being worded apart.
fn differ(one: &BTreeSet<String>, other: &BTreeSet<String>) -> bool {
    let numbers = |set: &BTreeSet<String>| set.iter().filter(|word| is_number(word)).cloned().collect::<BTreeSet<_>>();
    let (a, b) = (numbers(one), numbers(other));
    // A time and a count under one key answer two different questions.
    let timed = |set: &BTreeSet<String>| set.iter().all(|word| word.ends_with("ms"));
    let plain = |set: &BTreeSet<String>| set.iter().all(|word| !word.ends_with("ms"));
    let alike = timed(&a) && timed(&b) || plain(&a) && plain(&b);
    let against = |yes: &BTreeSet<String>, no: &BTreeSet<String>| yes.contains("yes") && !yes.contains("no") && no.contains("no") && !no.contains("yes");
    !a.is_empty() && !b.is_empty() && alike && a.is_disjoint(&b) || against(one, other) || against(other, one)
}

/// One choice, and the place it came from.
#[derive(Clone, Copy)]
struct Said<'a> {
    attempt: usize,
    rank: usize,
    choice: &'a Choice,
}

/// One question, by everybody who named it alike.
type Group<'a> = Vec<Said<'a>>;

fn voices(group: &Group) -> usize {
    group.iter().map(|said| said.attempt).collect::<BTreeSet<_>>().len()
}

fn rank(group: &Group) -> usize {
    group.iter().map(|said| said.rank).min().unwrap_or(usize::MAX)
}

pub fn read(attempts: &[Answer], prompt: &str) -> Reading {
    let mut out = Reading { attempts: attempts.iter().map(|attempt| attempt.name.clone()).collect(), planned: true, ..Reading::default() };
    let known = words(prompt);
    let mut groups: Vec<Group> = Vec::new();
    for (attempt, answer) in attempts.iter().enumerate() {
        for (rank, choice) in answer.choices.iter().enumerate() {
            let said = Said { attempt, rank, choice };
            let alike = |other: &Choice| {
                words(&other.key) == words(&choice.key) || other.topic == choice.topic && bare(&other.key, &known) == bare(&choice.key, &known)
            };
            match groups.iter_mut().find(|group| alike(group[0].choice)) {
                Some(group) => group.push(said),
                None => groups.push(vec![said]),
            }
        }
    }
    let (mut shared, lone): (Vec<Group>, Vec<Group>) = groups.into_iter().partition(|group| voices(group) > 1);
    shared.sort_by_key(rank);
    let mut unclear = Vec::new();
    for group in &shared {
        settle(attempts, group, prompt, &mut out, &mut unclear);
    }
    // Under one topic but named differently: perhaps one question, perhaps not.
    let mut topics: BTreeMap<&str, Group> = BTreeMap::new();
    for said in lone.into_iter().flatten() {
        topics.entry(&said.choice.topic).or_default().push(said);
    }
    let mut topics: Vec<(&str, Group)> = topics.into_iter().collect();
    topics.sort_by_key(|(_, group)| rank(group));
    let mut raised = Vec::new();
    for (topic, group) in topics {
        if topic == "other" || voices(&group) < 2 {
            raised.extend(group);
            continue;
        }
        let answers = group.iter().map(|said| (format!("{}: {}", said.choice.key, said.choice.answer), vec![said.attempt])).collect();
        unclear.push(decision(attempts, topic, answers, Nature::Unclear));
    }
    raised.sort_by_key(|said| said.rank);
    out.raised = raised.iter().map(|said| Raised { question: said.choice.key.clone(), answer: said.choice.answer.clone(), attempt: attempts[said.attempt].name.clone() }).collect();
    out.split.extend(unclear);
    out
}

/// Files one shared question under agreed, split, or not clear.
fn settle(attempts: &[Answer], group: &Group, prompt: &str, out: &mut Reading, unclear: &mut Vec<Decision>) {
    // An attempt that used one key twice gave one answer in two parts.
    let mut own: BTreeMap<usize, (BTreeSet<String>, Vec<&str>)> = BTreeMap::new();
    for said in group {
        let entry = own.entry(said.attempt).or_default();
        entry.0.extend(value(said.choice));
        entry.1.push(&said.choice.answer);
    }
    let mut answers: Vec<(BTreeSet<String>, String, Vec<usize>)> = Vec::new();
    for (attempt, (value, text)) in own {
        match answers.iter_mut().find(|(other, ..)| *other == value) {
            Some((.., who)) => who.push(attempt),
            None => answers.push((value, text.join(", "), vec![attempt])),
        }
    }
    let question = &group[0].choice.key;
    if let [(value, answer, who)] = &answers[..] {
        let item = Assumption { question: question.clone(), answer: answer.clone(), attempts: who.len(), observed: false };
        // "three tries" gives 3, and "15 min" gives 15 minutes.
        let given = said(prompt, answer) || (value.iter().all(|word| is_number(word)) && value.is_subset(&words(prompt)));
        if given { out.said.push(item) } else { out.assumed.push(item) }
        return;
    }
    // Answers join one side unless something rules them out, so a chain of
    // vague wordings claims less, never more.
    let mut sides: Vec<usize> = (0..answers.len()).collect();
    for one in 0..answers.len() {
        for other in 0..one {
            if !differ(&answers[one].0, &answers[other].0) {
                let (from, to) = (sides[one], sides[other]);
                sides.iter_mut().filter(|side| **side == from).for_each(|side| *side = to);
            }
        }
    }
    let apart = sides.iter().any(|side| *side != sides[0]);
    let taken: Vec<(&str, String)> =
        answers.iter().zip(&sides).flat_map(|((.., who), side)| who.iter().map(|at| (attempts[*at].agent.as_str(), side.to_string()))).collect();
    let nature = if apart { nature(taken.iter().map(|(agent, side)| (*agent, side.as_str()))) } else { Nature::Unclear };
    let answers = answers.into_iter().map(|(_, text, who)| (text, who)).collect();
    let decision = decision(attempts, question, answers, nature);
    if apart { out.split.push(decision) } else { unclear.push(decision) }
}

fn decision(attempts: &[Answer], question: &str, mut answers: Vec<(String, Vec<usize>)>, nature: Nature) -> Decision {
    answers.sort_by_key(|(_, who)| std::cmp::Reverse(who.len()));
    let counts: Vec<usize> = answers.iter().map(|(_, who)| who.len()).collect();
    let spread = spread(&counts, counts.iter().sum());
    let silent: Vec<usize> = (0..attempts.len()).filter(|at| !answers.iter().any(|(_, who)| who.contains(at))).collect();
    if !silent.is_empty() {
        answers.push((UNRAISED.into(), silent));
    }
    let named = |who: Vec<usize>| who.into_iter().map(|at| attempts[at].name.clone()).collect();
    Decision { question: question.to_owned(), answers: answers.into_iter().map(|(text, who)| (text, named(who))).collect(), nature, spread, observed: false }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::split::brief;

    fn answer(name: &str, choices: &[(&str, &str, &str)]) -> Answer {
        let choices = choices.iter().map(|(topic, key, answer)| Choice { topic: (*topic).into(), key: (*key).into(), answer: (*answer).into() }).collect();
        Answer { name: name.into(), agent: name.split('#').next().unwrap().into(), choices }
    }

    #[test]
    fn a_number_is_the_same_in_digits_and_in_words() {
        let answers = [answer("a", &[("limit", "max attempts", "3"), ("timing", "lock duration", "15 minutes")]), answer("b", &[("limit", "max attempts", "three"), ("timing", "lock duration", "15 min")])];
        let count = |prompt: &str| {
            let reading = read(&answers, prompt);
            assert!(reading.split.is_empty());
            (reading.said.len(), reading.assumed.len())
        };
        assert_eq!(count("Lock the account"), (0, 2));
        assert_eq!(count("Lock the account for 15 min after three failed logins"), (2, 0));
    }

    #[test]
    fn finds_the_decisions_in_chatter() {
        let output = "I read {client.mjs}.\n```json\n{\"decisions\": [{\"topic\": \"limit\", \"key\": \"draft\", \"answer\": 1}]}\n```\nFinal:\n\
            {\"decisions\": [{\"topic\": \"Limit\", \"key\": \"max_attempts\", \"answer\": 3}, {\"topic\": \"odd\", \"key\": \"jitter\", \"answer\": true}, {\"key\": \"empty\"}]}\nDone {ok}";
        let expected = [("limit", "max attempts", "3"), ("other", "jitter", "yes")];
        assert_eq!(choices(output).unwrap(), answer("a", &expected).choices);
        assert_eq!(choices("{\"decisions\": []}"), Some(vec![]));
        assert_eq!(choices("{\"decisions\": [\"three tries\"]}"), None);
        assert_eq!(choices("{\"decisions\": [{\"key\": \"cut o"), None);
        assert_eq!(choices(&instruction("Add retries")), None, "an echoed instruction is not an answer");
    }

    #[test]
    fn one_question_in_two_wordings_meets() {
        let reading = read(
            &[
                answer("a", &[("timing", "retry delay", "1s"), ("limit", "max retries", "3 retries"), ("output", "jitter", "yes")]),
                answer("b", &[("timing", "delay", "1000 ms"), ("limit", "retry count", "5"), ("output", "jitter", "no")]),
            ],
            "Add retries to the client",
        );
        assert_eq!((reading.assumed[0].question.as_str(), reading.assumed[0].attempts), ("retry delay", 2));
        let split: Vec<_> = reading.split.iter().map(|item| (item.question.as_str(), item.nature)).collect();
        assert_eq!(split, [("max retries", Nature::Split), ("jitter", Nature::Split)]);
        assert!(reading.raised.is_empty());
    }

    #[test]
    fn nothing_is_claimed_from_different_words() {
        let reading = read(
            &[
                answer("a", &[("limit", "max retries", "3"), ("timing", "backoff", "exponential"), ("tests", "tests", "yes")]),
                answer("b", &[("limit", "max attempts", "3"), ("timing", "backoff", "doubling each time")]),
            ],
            "Add retries",
        );
        assert!(reading.assumed.is_empty(), "3 retries are 4 attempts");
        assert!(reading.split.iter().all(|item| item.nature == Nature::Unclear));
        assert_eq!(reading.split.iter().map(|item| item.question.as_str()).collect::<Vec<_>>(), ["backoff", "limit"]);
        assert_eq!(reading.raised[0].question, "tests");
        let brief = brief(&reading);
        assert!(brief.contains("- limit: max retries: 3 or max attempts: 3?") && brief.contains("- tests: yes (a)") && !brief.contains("Decide these"), "{brief}");
    }

    #[test]
    fn silence_is_not_an_answer() {
        let tries = |name, value| answer(name, &[("limit", "max attempts", value)]);
        let nature = |attempts: &[Answer]| read(attempts, "").split[0].nature;
        assert_eq!(nature(&[tries("a#1", "3"), tries("a#2", "3"), tries("b#1", "5"), tries("b#2", "5")]), Nature::Habit);
        assert_eq!(nature(&[tries("a#1", "3"), tries("a#2", "5"), tries("b#1", "5"), answer("b#2", &[])]), Nature::CoinFlip);
        let reading = read(&[tries("a", "3"), tries("b", "5"), answer("c", &[])], "");
        assert_eq!(reading.split[0].nature, Nature::Split);
        assert_eq!(reading.split[0].answers[2], (UNRAISED.to_owned(), vec!["c".to_owned()]));
        assert!(brief(&reading).contains("max attempts: 3 or 5?"));
    }

    #[test]
    fn answers_in_the_prompt_are_not_assumed() {
        let tries = |name| answer(name, &[("limit", "max attempts", "3")]);
        let reading = read(&[tries("a"), tries("b")], "Try 3 times");
        assert_eq!((reading.assumed.len(), reading.said.len()), (0, 1));
    }
}

//! Lines attempts up question by question: where they part, and what they all
//! took for granted.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::facts::{Answers, Facts};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Nature {
    /// An agent disagrees with itself: nothing in the prompt settles this.
    CoinFlip,
    /// Each agent is sure, and they differ: you get the agent's habit.
    Habit,
    /// One attempt per agent, so the two cannot be told apart.
    Split,
}

#[derive(Debug, Serialize)]
pub struct Decision {
    pub question: String,
    /// Each answer and the attempts that gave it, the most common first.
    pub answers: Vec<(String, Vec<String>)>,
    pub nature: Nature,
    /// 1 when every attempt answers differently, near 0 when one stands out.
    pub spread: f64,
    /// Seen by running the code rather than by reading it.
    pub observed: bool,
}

/// An answer the attempts share and the prompt does not contain.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Assumption {
    pub question: String,
    pub answer: String,
    pub attempts: usize,
    pub observed: bool,
}

#[derive(Debug, Serialize)]
pub struct Reading {
    pub attempts: Vec<String>,
    pub split: Vec<Decision>,
    pub assumed: Vec<Assumption>,
    /// Shared answers that the prompt does contain.
    pub said: Vec<Assumption>,
}

pub struct Attempt {
    pub name: String,
    pub agent: String,
    pub facts: Facts,
    /// Answers to probes, by the probe's command.
    pub observed: Answers,
}

const ABSENT: &str = "not decided";
// Numbers every program is full of.
const PLAIN: &[&str] = &["-1", "0", "1", "2", "10", "16", "32", "60", "64", "100", "1000", "1024", "3600", "60000"];

/// Normalized entropy of how the attempts spread over the answers.
fn spread(counts: &[usize], total: usize) -> f64 {
    let entropy: f64 = counts.iter().map(|count| *count as f64 / total as f64).map(|share| -share * share.log2()).sum();
    if total > 1 { entropy / (total as f64).log2() } else { 0.0 }
}

fn nature(attempts: &[Attempt], answers: &[String]) -> Nature {
    let mut own: BTreeMap<&str, (usize, BTreeSet<&str>)> = BTreeMap::new();
    for (attempt, answer) in attempts.iter().zip(answers) {
        let entry = own.entry(&attempt.agent).or_default();
        entry.0 += 1;
        entry.1.insert(answer);
    }
    if own.values().any(|(_, answers)| answers.len() > 1) {
        Nature::CoinFlip
    } else if own.values().all(|(count, _)| *count > 1) {
        Nature::Habit
    } else {
        Nature::Split
    }
}

/// `900000` under a name that ends in milliseconds is 15 minutes.
fn duration(value: &str, names: &BTreeSet<&str>) -> Option<String> {
    let value: f64 = value.parse().ok()?;
    let ends = |unit: &[&str]| names.iter().any(|name| name.split(' ').next_back().is_some_and(|word| unit.contains(&word)));
    let seconds = if ends(&["ms", "millis"]) {
        value / 1000.0
    } else if ends(&["seconds", "secs", "sec"]) {
        value
    } else {
        return None;
    };
    [(86400.0, "days"), (3600.0, "hours"), (60.0, "minutes"), (1.0, "seconds")]
        .into_iter()
        .find(|(size, _)| seconds >= *size && seconds % size == 0.0)
        .map(|(size, unit)| format!("{} {unit}", seconds / size))
}

/// Whether the prompt holds an answer as a whole word.
fn said(prompt: &str, answer: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '.';
    prompt.match_indices(answer).any(|(at, _)| {
        let before = prompt[..at].chars().next_back();
        let mut after = prompt[at + answer.len()..].chars();
        let next = after.next();
        let ends = next == Some('.') && after.next().is_none_or(char::is_whitespace);
        !before.is_some_and(word) && (ends || !next.is_some_and(word))
    })
}

pub fn read(attempts: &[Attempt], prompt: &str) -> Reading {
    let mut out = Reading { attempts: attempts.iter().map(|attempt| attempt.name.clone()).collect(), split: Vec::new(), assumed: Vec::new(), said: Vec::new() };
    for observed in [true, false] {
        let side = |attempt: &'_ Attempt| if observed { attempt.observed.clone() } else { attempt.facts.stated.clone() };
        compare(attempts, &attempts.iter().map(side).collect::<Vec<_>>(), observed, prompt, &mut out);
    }
    // A number under one name is comparable only where two attempts named it.
    let numbers: Vec<Answers> = attempts
        .iter()
        .map(|attempt| attempt.facts.numbers.iter().map(|(name, values)| (name.clone(), values.iter().cloned().collect::<Vec<_>>().join(", "))).collect())
        .collect();
    let differs = |name: &String| numbers.iter().filter_map(|own| own.get(name)).collect::<BTreeSet<_>>().len() > 1;
    let disputed: Vec<Answers> = numbers.iter().map(|own| own.iter().filter(|(name, _)| differs(name)).map(|(name, value)| (name.clone(), value.clone())).collect()).collect();
    compare(attempts, &disputed, false, prompt, &mut out);
    shared_numbers(attempts, prompt, &mut out);
    out.split.sort_by(|a, b| b.observed.cmp(&a.observed).then(b.spread.total_cmp(&a.spread)).then_with(|| a.question.cmp(&b.question)));
    out
}

fn compare(attempts: &[Attempt], sides: &[Answers], observed: bool, prompt: &str, out: &mut Reading) {
    let questions: BTreeSet<&String> = sides.iter().flat_map(BTreeMap::keys).collect();
    for question in questions {
        let answers: Vec<String> = sides.iter().map(|side| side.get(question).cloned().unwrap_or_else(|| ABSENT.into())).collect();
        let mut groups: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for (attempt, answer) in attempts.iter().zip(&answers) {
            groups.entry(answer).or_default().push(attempt.name.clone());
        }
        // Something only one attempt brought up is its own idea, not a question
        // the others left open.
        if answers.iter().filter(|answer| *answer != ABSENT).count() < 2 {
            continue;
        }
        if groups.len() == 1 {
            let item = Assumption { question: question.clone(), answer: answers[0].clone(), attempts: attempts.len(), observed };
            if said(prompt, &item.answer) { out.said.push(item) } else { out.assumed.push(item) }
            continue;
        }
        // Leaving out a package or a setting is a choice. Leaving out a
        // rounding call mostly means there was nothing to round.
        let named = groups.keys().filter(|answer| **answer != ABSENT).count();
        if !observed && named == 1 && groups.len() == 2 && !matches!(question.as_str(), "new dependencies" | "environment variables" | "status codes") {
            continue;
        }
        let counts: Vec<usize> = groups.values().map(Vec::len).collect();
        let mut groups: Vec<_> = groups.into_iter().map(|(answer, names)| (answer.to_owned(), names)).collect();
        groups.sort_by_key(|(answer, names)| (answer == ABSENT, std::cmp::Reverse(names.len())));
        out.split.push(Decision { question: question.clone(), nature: nature(attempts, &answers), spread: spread(&counts, attempts.len()), answers: groups, observed });
    }
}

/// Numbers most attempts chose, whatever each of them called it.
fn shared_numbers(attempts: &[Attempt], prompt: &str, out: &mut Reading) {
    let mut chosen: BTreeMap<&str, (BTreeSet<usize>, BTreeSet<&str>)> = BTreeMap::new();
    for (at, attempt) in attempts.iter().enumerate() {
        for (name, values) in &attempt.facts.numbers {
            for value in values {
                let entry = chosen.entry(value).or_default();
                entry.0.insert(at);
                entry.1.insert(name);
            }
        }
    }
    for (value, (who, names)) in chosen {
        if who.len() < 2 || who.len() * 2 <= attempts.len() || PLAIN.contains(&value) {
            continue;
        }
        let answer = duration(value, &names).map_or_else(|| value.to_owned(), |time| format!("{value} ({time})"));
        let question = names.iter().take(4).copied().collect::<Vec<_>>().join(", ");
        let item = Assumption { question, answer, attempts: who.len(), observed: false };
        if said(prompt, value) { out.said.push(item) } else { out.assumed.push(item) }
    }
}

/// The open questions as a block to finish and paste under the prompt.
pub fn brief(reading: &Reading) -> String {
    let flat = |answer: &str| answer.lines().collect::<Vec<_>>().join(" / ");
    let mut out = String::from("Decide these before the next run:\n\n");
    for decision in &reading.split {
        let answers: Vec<String> = decision.answers.iter().filter(|(answer, _)| answer != ABSENT).map(|(answer, _)| flat(answer)).collect();
        out.push_str(&format!("- {}: {}?\n", decision.question, answers.join(" or ")));
    }
    if !reading.assumed.is_empty() {
        out.push_str("\nConfirm or change these; every attempt assumed them:\n\n");
        for item in &reading.assumed {
            out.push_str(&format!("- {}: {}\n", item.question, flat(&item.answer)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attempt(name: &str, stated: &[(&str, &str)], numbers: &[(&str, &str)]) -> Attempt {
        let stated = stated.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect();
        let numbers = numbers.iter().map(|(key, value)| ((*key).to_owned(), BTreeSet::from([(*value).to_owned()]))).collect();
        let agent = name.split('#').next().unwrap().to_owned();
        Attempt { name: name.into(), agent, facts: Facts { stated, numbers }, observed: Answers::new() }
    }

    #[test]
    fn tells_coin_flips_from_habits() {
        let reading = read(
            &[
                attempt("a#1", &[("tests", "none")], &[("retries", "3"), ("timeout", "5")]),
                attempt("a#2", &[("tests", "none")], &[("retries", "7"), ("timeout", "5")]),
                attempt("b#1", &[("tests", "none")], &[("retries", "3"), ("timeout", "9"), ("odd", "4")]),
                attempt("b#2", &[("tests", "none")], &[("retries", "3"), ("timeout", "9")]),
            ],
            "",
        );
        let natures: BTreeMap<&str, Nature> = reading.split.iter().map(|item| (item.question.as_str(), item.nature)).collect();
        assert_eq!(natures, BTreeMap::from([("retries", Nature::CoinFlip), ("timeout", Nature::Habit)]));
        assert_eq!(reading.split[0].question, "timeout", "an even split is wider than a lone dissenter");
        assert!(brief(&reading).contains("- retries: 3 or 7?"));
    }

    #[test]
    fn one_attempt_each_cannot_tell() {
        let reading = read(&[attempt("a", &[], &[("x", "4")]), attempt("b", &[], &[("x", "5")])], "");
        assert_eq!((reading.split[0].nature, reading.split[0].spread), (Nature::Split, 1.0));
    }

    #[test]
    fn agreement_the_prompt_never_asked_for_is_an_assumption() {
        let attempts = || [attempt("a", &[("status codes", "429")], &[("lock ms", "900000"), ("max tries", "5")]), attempt("b", &[("status codes", "429")], &[("window ms", "900000"), ("limit", "5")])];
        let reading = read(&attempts(), "Lock the account after 5 tries.");
        assert!(reading.split.is_empty());
        let assumed: Vec<&str> = reading.assumed.iter().map(|item| item.answer.as_str()).collect();
        assert_eq!(assumed, ["429", "900000 (15 minutes)"]);
        assert_eq!(reading.said[0].answer, "5");
        assert_eq!(read(&attempts(), "Lock for 1.5 hours after 15 tries").said.len(), 0, "5 is not in 1.5 or 15");
    }
}

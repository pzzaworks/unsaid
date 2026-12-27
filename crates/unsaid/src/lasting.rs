//! Tells a sentence that holds beyond its day ("we round every line") from one
//! that is over once it is done ("round this line").
//!
//! What each word says about that was learnt from made-up messages in many
//! languages by `scripts/lasting/learn.mjs`, which writes `lasting.bin`: for
//! each of its places one signed byte, and in front of them what a byte is
//! worth and what a sentence starts with, as two little-endian `f32`.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use agent_sessions::seek::plain;
use regex::Regex;

use crate::script::{count, is_joined};

static LEARNT: &[u8] = include_bytes!("lasting.bin");
const HEAD: usize = 8;

fn number(at: usize) -> f32 {
    f32::from_le_bytes([LEARNT[at], LEARNT[at + 1], LEARNT[at + 2], LEARNT[at + 3]])
}

/// The place of a trait of a sentence (FNV-1a). Two may share one.
fn place(name: &str) -> usize {
    let hash = name.bytes().fold(0x811c_9dc5_u32, |hash, byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193));
    (hash ^ (hash >> 16)) as usize % (LEARNT.len() - HEAD)
}

/// Small letters without their marks, so that `NEVER` and `never` are one word.
fn small(sentence: &str) -> String {
    sentence.chars().flat_map(char::to_lowercase).filter_map(plain).collect()
}

/// The words and signs of a sentence, how they follow each other, and the parts
/// of each word, because many languages say `must not` with an ending.
fn traits(sentence: &str, first: bool, last: bool) -> BTreeSet<usize> {
    static WORDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}']+|[^\s\p{L}\p{N}]").expect("a valid pattern"));
    // An address or a path is one sign: the words in it say nothing about the sentence.
    let small: Vec<String> = small(sentence).split_whitespace().map(|word| if word.contains('/') && word.chars().count() > 3 { "/".into() } else { word.into() }).collect();
    let small = small.join(" ");
    let words: Vec<&str> = WORDS.find_iter(&small).map(|word| if word.as_str().chars().all(char::is_numeric) { "0" } else { word.as_str() }).collect();
    let mut out = BTreeSet::new();
    let mut add = |name: String| {
        out.insert(place(&name));
    };
    for (at, word) in words.iter().enumerate() {
        add(format!("w {word}"));
        if let Some(next) = words.get(at + 1) {
            add(format!("b {word} {next}"));
        }
        if word.starts_with(char::is_alphabetic) {
            let marked: Vec<char> = std::iter::once('<').chain(word.chars()).chain(['>']).collect();
            for size in [4, 5] {
                marked.windows(size).for_each(|part| add(format!("c {}", part.iter().collect::<String>())));
            }
        }
        // Without spaces between words, each two signs may be one.
        if word.chars().any(is_joined) {
            let signs: Vec<char> = word.chars().collect();
            signs.windows(2).for_each(|pair| add(format!("z {}{}", pair[0], pair[1])));
        }
    }
    if let (Some(start), Some(end)) = (words.first(), words.last()) {
        add(format!("s {start}"));
        add(format!("e {end}"));
        if let Some(next) = words.get(1) {
            add(format!("s2 {start} {next}"));
        }
    }
    let long: usize = words.iter().map(|word| count(word)).sum();
    add(format!("l {}", [4, 7, 12, 20].iter().filter(|size| long >= **size).count()));
    add(if first { "first" } else { "later" }.into());
    add(if last { "last" } else { "before" }.into());
    if sentence.chars().any(char::is_numeric) {
        add("number".into());
    }
    out
}

/// Open signs of a rule. One said in one breath has little else to be known by,
/// and an errand rarely has one.
static SIGNS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:always|never|every ?time|from now on|by default|no longer|with us)\b").expect("a valid pattern"));
/// What such a sign adds.
const SIGN: f32 = 1.5;

/// For how many days a sentence says it holds, when it names a while: "for now", "today", "until Friday".
pub fn days(sentence: &str) -> Option<i64> {
    // What starts today has no end.
    static OPEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:(?:from|starting|beginning) (?:today|tonight|this \w+)|as of (?:today|now))\b").expect("a valid pattern"));
    static WHILE: LazyLock<[(Regex, i64); 4]> = LazyLock::new(|| {
        let of = |words: &str| Regex::new(&format!(r"\b(?:{words})\b")).expect("a valid pattern");
        [
            (of(r"today|tonight|this (?:morning|afternoon|evening|time)|for once"), 1),
            (of(r"tomorrow"), 2),
            (of(r"this week|(?:until|till) (?:mon|tues|wednes|thurs|fri|satur|sun)day"), 7),
            (of(r"for now|for the moment|for the time being|temporar\w+|in this (?:release|version|sprint)|this (?:release|sprint)"), 21),
        ]
    });
    let small = small(sentence);
    if OPEN.is_match(&small) {
        return None;
    }
    // "Today" in a rule for every day names no end, and in a long sentence it may be about the rest of it. "For now" always does.
    let held = |days: i64| days < 7 && (small.split_whitespace().count() > 12 || SIGNS.is_match(&small));
    // "We never deploy on Fridays, last time I sat here until Sunday": the while is in the story, not in the rule.
    let beside = |words: &Regex| small.split([',', ';']).any(|part| SIGNS.is_match(part) && !words.is_match(part));
    WHILE.iter().find(|(words, days)| words.is_match(&small) && !held(*days) && (*days > 7 || !beside(words))).map(|(_, days)| *days)
}

/// The words that speak most for a sentence holding, the strongest first.
pub fn because(sentence: &str) -> Vec<String> {
    const MOST: usize = 3;
    let words = sentence.split_whitespace().map(|word| word.trim_matches(|sign: char| !sign.is_alphanumeric())).filter(|word| !word.is_empty());
    let sum = |text: &str| traits(text, false, false).iter().map(|place| f32::from(LEARNT[HEAD + place] as i8)).sum::<f32>();
    let bare = sum("-");
    let mut found: Vec<(f32, &str)> = words.map(|word| (if SIGNS.is_match(&small(word)) { f32::MAX } else { sum(word) - bare }, word)).filter(|(value, _)| *value > 0.0).collect();
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut out: Vec<String> = Vec::new();
    for (_, word) in found {
        if out.len() < MOST && !out.iter().any(|known| known == word) {
            out.push(word.to_owned());
        }
    }
    out
}

/// How sure it is that a sentence of a message holds in later sessions too: 0 to 1.
pub fn sure(sentence: &str, first: bool, last: bool) -> f64 {
    let traits = traits(sentence, first, last);
    let sum: f32 = traits.iter().map(|place| f32::from(LEARNT[HEAD + place] as i8)).sum();
    let sign = if SIGNS.is_match(&small(sentence)) && !sentence.ends_with('?') { SIGN } else { 0.0 };
    let value = number(4) + sum * number(0) / (traits.len() as f32).sqrt() + sign;
    1.0 / (1.0 + f64::from(-value).exp())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_is_told_from_an_errand() {
        for (rule, errand) in [
            ("we round every line, not the total", "round this line"),
            ("fridays we dont deploy", "deploy it now"),
            ("sessions always last eight hours here", "show me the sessions table"),
            ("commit messages in lowercase, always", "delete that file"),
        ] {
            let of = |text: &str| sure(text, true, true);
            assert!(of(rule) > of(errand) + 0.15, "{rule}: {}, {errand}: {}", of(rule), of(errand));
        }
    }

    #[test]
    fn large_letters_make_no_difference() {
        assert_eq!(sure("Customer numbers ALWAYS have six digits", true, true), sure("customer numbers always have six digits", true, true));
        assert!((0.0..=1.0).contains(&sure("", true, true)));
    }

    #[test]
    fn a_while_ends_and_a_beginning_does_not() {
        assert_eq!([days("for now we never send mails"), days("until friday no deploys"), days("from today on we use tabs"), days("we meet on thursdays, starting this week"), days("we use tabs")], [Some(21), Some(7), None, None, None]);
    }
}

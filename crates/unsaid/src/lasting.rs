//! Tells a sentence that holds beyond its day ("we round every line") from one
//! that is over once it is done ("round this line"), by the words in it.
//!
//! What each word says about that was learnt from made-up messages in many
//! languages by `scripts/lasting/learn.mjs`, which writes `lasting.bin`: for
//! each of its places one signed byte, and in front of them what a byte is
//! worth and what a sentence starts with, as two little-endian `f32`.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use agent_sessions::seek::plain;
use regex::Regex;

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

/// Small letters without their marks, so that `HEP` and `hep` are one word, and `düzelt` and `duzelt`.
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
        let signs: Vec<char> = word.chars().collect();
        if signs[0].is_alphabetic() {
            let marked: Vec<char> = std::iter::once('<').chain(signs.iter().copied()).chain(['>']).collect();
            for size in [4, 5] {
                marked.windows(size).for_each(|part| add(format!("c {}", part.iter().collect::<String>())));
            }
        }
        // Without spaces between words, two signs stand for one.
        if signs.iter().any(|sign| matches!(sign, '\u{3040}'..='\u{30ff}' | '\u{4e00}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}')) {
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
    add(format!("l {}", [4, 7, 12, 20].iter().filter(|size| words.len() >= **size).count()));
    add(if first { "first" } else { "later" }.into());
    add(if last { "last" } else { "before" }.into());
    if sentence.chars().any(char::is_numeric) {
        add("number".into());
    }
    out
}

/// Open signs of a rule, as `plain` has them. A rule said in one breath has
/// little else to be known by, and an errand rarely has one.
static SIGNS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\b(?:always|never|every ?time|from now on|by default|no longer|with us",
        r"|hep|her zaman|her seferinde|asla|sakin|bundan sonra|bundan boyle|artik|bizde|surekli",
        r"|immer|nie|niemals|ab jetzt|ab sofort|bei uns|siempre|nunca|jamas|a partir de ahora|toujours|jamais|chez nous|desormais",
        r"|sempre|mai|d'ora in poi|da noi|a partir de agora|altijd|nooit|voortaan|bij ons|zawsze|nigdy|od teraz|u nas",
        r"|всегда|никогда|у нас|завжди|ніколи|alltid|aldrig|selalu|jangan pernah|hamesha|kabhi)\b",
        r"|总是|从不|以后|一律|いつも|常に|必ず|今後|항상|절대|앞으로|دائما|أبدا"
    ))
    .expect("a valid pattern")
});
/// What such a sign adds.
const SIGN: f32 = 1.5;

/// For how many days a sentence says it holds, when it names a while: "for now", "today", "until Friday".
pub fn days(sentence: &str) -> Option<i64> {
    // What starts today has no end.
    static OPEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:from (?:today|tonight|this \w+)|as of (?:today|now)|bugunden (?:itibaren|sonra)|ab heute|desde hoy|a partir (?:de hoy|d'aujourd'hui))\b").expect("a valid pattern"));
    static WHILE: LazyLock<[(Regex, i64); 4]> = LazyLock::new(|| {
        let of = |words: &str| Regex::new(&format!(r"\b(?:{words})\b")).expect("a valid pattern");
        [
            (of(r"today|tonight|this (?:morning|afternoon|evening|time)|for once|bugun\w*|bu (?:gece|aksam|sabah|sefer)|heute|dieses mal|hoy|esta (?:noche|vez)|aujourd'hui|cette fois"), 1),
            (of(r"tomorrow|yarin\w*|morgen (?:noch|frueh|fruh)|manana (?:no|todavia)"), 2),
            (of(r"this week|until (?:mon|tues|wednes|thurs|fri|satur|sun)day|till (?:mon|tues|wednes|thurs|fri|satur|sun)day|bu hafta\w*|(?:pazartesi|sali|carsamba|persembe|cuma|cumartesi|pazar)y?[ae] kadar|diese woche|bis (?:montag|dienstag|mittwoch|donnerstag|freitag|samstag|sonntag)|esta semana|cette semaine"), 7),
            (of(r"for now|for the moment|for the time being|temporar\w+|in this (?:release|version|sprint)|this (?:release|sprint)|simdilik|su anlik|gecici\w*|bu (?:surum|sprint)\w*|vorerst|erstmal|fuers erste|furs erste|por ahora|de momento|pour l'instant|pour le moment|per ora|voorlopig|na razie"), 21),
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
    let small = small(sentence);
    let sign = if SIGNS.is_match(&small) && !sentence.ends_with(['?', '？']) { SIGN } else { 0.0 };
    let value = number(4) + sum * number(0) / (traits.len() as f32).sqrt() + sign;
    1.0 / (1.0 + f64::from(-value).exp())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_is_told_from_an_errand_in_many_languages() {
        for (rule, errand) in [
            ("we round every line, not the total", "round this line"),
            ("fridays we dont deploy", "deploy it now"),
            ("bizde oturumlar hep sekiz saat", "oturum tablosunu göster"),
            ("commit mesajlari ingilizce olsun hep", "su dosyayi sil"),
            ("Wir nutzen immer Postgres", "mach den Knopf blau"),
            ("los precios siempre van sin IVA", "cambia el color del botón"),
            ("on écrit toujours les dates en ISO", "ajoute un bouton"),
        ] {
            assert!(sure(rule, true, true) > sure(errand, true, true) + 0.15, "{rule}: {}, {errand}: {}", sure(rule, true, true), sure(errand, true, true));
        }
    }

    #[test]
    fn marks_and_large_letters_make_no_difference() {
        assert_eq!(sure("Müşteri numarası HEP altı hane", true, true), sure("musteri numarasi hep alti hane", true, true));
        assert!((0.0..=1.0).contains(&sure("", true, true)));
    }
}

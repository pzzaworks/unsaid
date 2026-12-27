//! Takes a text apart in whatever script it is written, without knowing its
//! language. English is the only one whose words are known here.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use agent_sessions::seek::{EMPTY, stems};
use regex::Regex;

/// Small words of an English sentence that are rare in others and that `EMPTY` has not: the shortest, and those that rules and errands begin with.
const SHORT: &[&str] = &["is", "it", "to", "of", "we", "my", "be", "if", "at", "by", "always", "never", "every", "don", "must", "keep", "before", "after", "show", "change", "move", "fix"];

/// Whether a text is English, by the small words that hardly another language has.
pub fn english(text: &str) -> bool {
    /// Every third word of an English message is one of them.
    const SHARE: usize = 10;
    let words: Vec<String> = text.split(|sign: char| !sign.is_alphanumeric()).filter(|word| word.chars().any(char::is_alphabetic)).map(str::to_lowercase).collect();
    let known = words.iter().filter(|word| SHORT.contains(&word.as_str()) || stems(word).iter().any(|word| EMPTY.contains(&word.as_str()))).count();
    let (latin, letters) = text.chars().filter(|sign| sign.is_alphabetic()).fold((0, 0), |(latin, all), sign| (latin + usize::from(sign.is_ascii()), all + 1));
    known > 0 && known * SHARE >= words.len() && 2 * latin >= letters
}

/// Whether words of this sign's script stand without spaces, in Chinese, Japanese and Thai as in Lao, Khmer and Burmese.
pub fn is_joined(sign: char) -> bool {
    matches!(sign, '\u{e00}'..='\u{eff}' | '\u{1000}'..='\u{109f}' | '\u{1780}'..='\u{17ff}' | '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}')
}

fn is_stop(sign: char) -> bool {
    matches!(sign, '。' | '！' | '？' | '｡' | '؟' | '۔' | '।' | '॥')
}

/// How many words a run of letters stands for.
pub fn count(word: &str) -> usize {
    let long = word.chars().count();
    if long > 2 && word.chars().any(is_joined) { long.div_ceil(2) } else { 1 }
}

/// The sentences of a message. A dot inside `6.90` or `a.ts` ends none.
pub fn sentences(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut from = 0;
    let mut signs = text.char_indices().peekable();
    while let Some((at, sign)) = signs.next() {
        let ends = is_stop(sign) || matches!(sign, '.' | '!' | '?' | ';' | '؛') && signs.peek().is_none_or(|(_, next)| next.is_whitespace());
        if ends {
            out.push(text[from..at + sign.len_utf8()].trim());
            from = at + sign.len_utf8();
        }
    }
    out.push(text[from..].trim());
    out.retain(|sentence| !sentence.is_empty());
    out
}

/// A text with its digits as English writes them.
pub fn digits(text: &str) -> String {
    // Where the zero of each script stands. Its other digits follow.
    const ZEROS: [char; 13] = ['\u{660}', '\u{6f0}', '\u{966}', '\u{9e6}', '\u{a66}', '\u{ae6}', '\u{be6}', '\u{c66}', '\u{ce6}', '\u{d66}', '\u{e50}', '\u{ed0}', '\u{ff10}'];
    let digit = |sign: char| ZEROS.iter().find_map(|zero| char::from_digit((sign as u32).checked_sub(*zero as u32)?, 10));
    text.chars().map(|sign| if sign.is_ascii() { sign } else { digit(sign).unwrap_or(sign) }).collect()
}

/// The numbers of a text, each without the marks between its digits.
pub fn numbers(text: &str) -> BTreeSet<String> {
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9](?:[.,:_]?[0-9])*").expect("a valid pattern"));
    NUMBER.find_iter(&digits(text)).map(|number| number.as_str().chars().filter(char::is_ascii_digit).collect::<String>().trim_start_matches('0').to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_is_told_from_what_is_not() {
        for text in ["we round every line, not the total", "never deploy on fridays", "Prices are in cents.", "please rename `Card.tsx` to Tile.tsx"] {
            assert!(english(text), "{text}");
        }
        for text in ["漢字列カキク", "yarn 4.2", "", "αβγδ API"] {
            assert!(!english(text), "{text}");
        }
    }

    #[test]
    fn sentences_end_as_their_script_ends_them() {
        assert_eq!(sentences("It is 6.90 in a.ts. Really?"), ["It is 6.90 in a.ts.", "Really?"]);
        assert_eq!(sentences("漢。字").len(), 2);
        assert_eq!(sentences("ا؟ ب").len(), 2);
    }

    #[test]
    fn numbers_are_the_same_in_every_script() {
        assert_eq!(numbers("１２ and ٤٥, 5,000"), ["12", "45", "5000"].map(String::from).into());
        assert_eq!((count("漢字列字"), count("prices")), (2, 1));
    }
}

//! What an agent noted of the user's words, as one plain English sentence. The
//! agent knows every language, so it says there what no table here could tell:
//! that something was a rule, and which.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use agent_sessions::seek::{EMPTY, stems};
use agent_sessions::words::{hide, line};
use regex::Regex;

use crate::script::numbers;

/// What an agent is asked for as its session starts. Trodden asks for `Decided:`
/// where both of them run, and one line is enough for one thing.
pub const ASK: &str = "When the user says something that later sessions have to know (how things are here, how they want it, what never to do), end that reply with `Noted: <it as one plain English sentence, numbers and names kept exactly>`, a line each. None for a request that is over once done or for what stands above, and no `Decided:` line for the same.";

/// A longer line is no rule, and a shorter one says nothing.
const LONG: std::ops::RangeInclusive<usize> = 8..=300;

/// The lines in which a reply notes something. Those in a block of code, in a
/// quote, or with a word before the mark are about notes and are none.
pub fn noted(reply: &str) -> Vec<String> {
    static MARK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^ {0,3}(?:(?:[-*+•]|\d{1,2}[.)])\s+)?([*_`]{0,3})Noted[*_]{0,3}[:：][*_`]{0,3}\s*(.*)$").expect("a valid pattern"));
    if !reply.contains("Noted") {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::new();
    let mut fence: Option<&str> = None;
    for row in reply.lines() {
        let bare = row.trim_start();
        if let Some(mark) = ["```", "~~~"].into_iter().find(|mark| bare.starts_with(mark)) {
            fence = if fence == Some(mark) { None } else { fence.or(Some(mark)) };
            continue;
        }
        let Some(found) = MARK.captures(row).filter(|_| fence.is_none()) else { continue };
        let text = found[2].trim();
        // What opened in front of the mark closes at the end of the line.
        let text = if found[1].is_empty() { text } else { text.trim_end_matches(['*', '_', '`']) };
        let text = hide(&line(text));
        if LONG.contains(&text.chars().count()) && !text.starts_with('<') && !out.contains(&text) {
            out.push(text);
        }
    }
    out
}

/// The words of a note that say what it is about.
pub fn about(note: &str) -> BTreeSet<String> {
    let mut words = stems(note);
    words.retain(|word| !EMPTY.contains(&word.as_str()) && !["alway", "never"].contains(&word.as_str()));
    words
}

/// Whether a note says more than the words it was made from, or says it in another language.
pub fn adds(note: &str, words: &str) -> bool {
    let (note, words) = (about(note), stems(words));
    note.intersection(&words).count() * 3 < note.len() * 2
}

/// Whether work may be held to a note: its numbers are those of the user. One
/// who wrote no digits may have written the number as a word.
pub fn holds(note: &str, words: &str) -> bool {
    let own = numbers(words);
    own.is_empty() || numbers(note).is_subset(&own)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_is_read_however_it_is_set() {
        for reply in ["Done.\n\nNoted: Prices are in cents.", "**Noted:** Prices are in cents.", "- **Noted: Prices are in cents.**", "1. Noted: Prices are in cents.", "`Noted: Prices are in cents.`", "*Noted*: Prices are in cents.\nNoted: Prices are in cents."] {
            assert_eq!(noted(reply), ["Prices are in cents."], "{reply}");
        }
        assert_eq!(noted("Noted: Sessions last 8 hours.\nNoted: Never touch `src/pay_old.ts`."), ["Sessions last 8 hours.", "Never touch `src/pay_old.ts`."]);
    }

    #[test]
    fn what_is_no_note_of_the_agent_is_left_out() {
        for reply in ["```\nNoted: Prices are in cents.\n```", "> Noted: Prices are in cents.", "I end with Noted: Prices are in cents.", "Noted: <it as one plain English sentence>", "Noted:", "Noted, prices are in cents.", "Decided: Prices are in cents.", "    Noted: Prices are in cents.", ASK] {
            assert_eq!(noted(reply), [""; 0], "{reply}");
        }
        assert_eq!(noted(&format!("Noted: the key is sk-{}", "ab-cd".repeat(3))), ["the key is [left out]"]);
    }

    #[test]
    fn a_note_in_other_words_adds_something_and_one_in_the_same_does_not() {
        assert!(!adds("Prices are always in cents.", "add a column. prices are in cents, always"));
        assert!(adds("Reset links last 45 minutes.", "20 was too short, make it 45"));
    }

    #[test]
    fn a_note_holds_with_the_numbers_of_the_user() {
        assert!(holds("Sessions last 8 hours.", "８漢字") && holds("Sessions last 8 hours.", "eight hours, as ever"));
        assert!(!holds("Sessions last 8 hours.", "12 hours"));
    }
}

//! Finds what was said about the same thing before, by the rare words two texts share.

use std::collections::{BTreeMap, BTreeSet};

/// How words for the same thing begin.
const SAME: &[&[&str]] = &[
    &["price", "cost"],
    &["picture", "image", "photo"],
    &["mail", "email"],
    &["tax", "vat"],
    &["shipping", "shipment", "deliver"],
    &["customer", "client"],
    &["refund", "return"],
    &["discount", "coupon"],
    &["colour", "color"],
    &["currency", "money"],
    &["booking", "reserv", "appoint"],
    &["language", "translat"],
    &["delete", "remove"],
];

/// What stands in every sentence, as `stems` has it. In a short past such a
/// word is as rare as one that says what a text is about.
pub const EMPTY: &[&str] = &[
    "the", "and", "let", "now", "way", "for", "that", "thi", "with", "our", "you", "your", "how", "out", "are", "was", "who", "pleas", "build", "add", "make", "write", "time", "thing", "like", "want", "need", "can", "could", "have", "has", "not", "but", "all", "one", "from", "into", "when", "what", "which", "will", "would", "shoul", "about", "again", "there", "then", "than", "them", "they", "their", "were", "been", "also", "just", "only", "some", "any", "more", "here", "where", "why", "its", "doe", "did", "done", "use", "used", "get", "got", "new", "two", "too", "very", "okay", "yes",
];

/// How a script writes its words.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Script {
    /// With a space around each, and what a word is about at its beginning.
    Letters,
    /// Without spaces, a sign or two for a word.
    Han,
    Katakana,
    /// With small words written onto the end.
    Hangul,
    /// With small words written onto the beginning.
    Semitic,
    /// Without spaces, a letter for a sound.
    Joined,
}

impl Script {
    fn of(sign: char) -> Self {
        match sign {
            '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}' | '々' => Self::Han,
            '\u{30a0}'..='\u{30ff}' | '\u{31f0}'..='\u{31ff}' | '\u{ff66}'..='\u{ff9f}' => Self::Katakana,
            '\u{ac00}'..='\u{d7af}' => Self::Hangul,
            '\u{590}'..='\u{6ff}' | '\u{750}'..='\u{77f}' => Self::Semitic,
            '\u{e00}'..='\u{eff}' | '\u{1000}'..='\u{109f}' | '\u{1780}'..='\u{17ff}' => Self::Joined,
            _ => Self::Letters,
        }
    }

    /// The fewest signs that say something, and how many make a piece. A text in such a script is found by all pieces of its words.
    fn piece(self) -> Option<(usize, usize)> {
        match self {
            Self::Letters => None,
            Self::Han => Some((1, 2)),
            Self::Hangul => Some((2, 2)),
            Self::Katakana => Some((2, 3)),
            Self::Semitic | Self::Joined => Some((3, 3)),
        }
    }
}

/// How much a stem says beside a whole word. A few letters out of the middle of one stand in others too.
pub fn weight(stem: &str) -> f64 {
    if stem.chars().next().is_some_and(|sign| matches!(Script::of(sign), Script::Semitic | Script::Joined)) { 0.5 } else { 1.0 }
}

/// How long a text is to read. A sign for a whole syllable or word counts as two.
pub fn length(text: &str) -> usize {
    text.chars().map(|sign| if matches!(Script::of(sign), Script::Han | Script::Katakana | Script::Hangul) || is_ending(sign) { 2 } else { 1 }).sum()
}

/// Hiragana mostly holds what is between the words and at their ends.
fn is_ending(sign: char) -> bool {
    ('\u{3040}'..='\u{309f}').contains(&sign)
}

/// What stands on, under or between the letters of one word and is none itself.
fn is_mark(sign: char) -> bool {
    matches!(sign, '\u{300}'..='\u{36f}' | '\u{200c}' | '\u{200d}' | '\u{640}' | '\u{64b}'..='\u{652}' | '\u{e47}'..='\u{e4e}' | '\u{ec8}'..='\u{ece}' | '\u{1037}' | '\u{1039}' | '\u{103a}' | '\u{17c9}'..='\u{17d3}')
        // The scripts of India lie in blocks of the same order.
        || ('\u{900}'..='\u{d7f}').contains(&sign) && matches!(u32::from(sign) % 0x80, 0x3c | 0x4d)
}

/// A small letter without its mark: many people type `cafe` for `café`.
pub fn plain(sign: char) -> Option<char> {
    Some(match sign {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ą' | 'ă' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'è' | 'é' | 'ê' | 'ë' | 'ę' | 'ě' => 'e',
        'ğ' => 'g',
        'ì' | 'í' | 'î' | 'ï' | 'ı' => 'i',
        'ł' => 'l',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ő' => 'o',
        'ř' => 'r',
        'ß' | 'ś' | 'ş' | 'š' | 'ș' => 's',
        'ț' | 'ť' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        'đ' => 'd',
        // Vietnamese has a block of its own, in the order of its vowels.
        '\u{1ea0}'..='\u{1eb7}' => 'a',
        '\u{1eb8}'..='\u{1ec7}' => 'e',
        '\u{1ec8}'..='\u{1ecb}' => 'i',
        '\u{1ecc}'..='\u{1ee3}' | 'ơ' => 'o',
        '\u{1ee4}'..='\u{1ef1}' | 'ư' => 'u',
        '\u{1ef2}'..='\u{1ef9}' => 'y',
        'ά' => 'α',
        'έ' => 'ε',
        'ή' => 'η',
        'ί' | 'ϊ' | 'ΐ' => 'ι',
        'ό' => 'ο',
        'ύ' | 'ϋ' | 'ΰ' => 'υ',
        'ώ' => 'ω',
        'ς' => 'σ',
        'ё' => 'е',
        'أ' | 'إ' | 'آ' => 'ا',
        'ى' => 'ي',
        'ة' => 'ه',
        // What stands alone after a letter, as the small form of `İ` has it.
        '\u{300}'..='\u{36f}' => return None,
        _ => sign,
    })
}

/// The words of a text by which another one about the same thing is found:
/// `resetLinkExpired` holds three, and `passwords` is `password`.
pub fn stems(text: &str) -> BTreeSet<String> {
    // Long enough to tell `price` from `print`, short enough for `rounding` and `rounded`.
    const LONG: usize = 5;
    // Greek and Cyrillic words change more of their end.
    const BENT: usize = 4;
    let mut words = vec![(Script::Letters, String::new())];
    let mut small = false;
    for sign in text.chars().filter(|sign| !is_mark(*sign)) {
        let (inside, script) = (sign.is_alphanumeric() && !is_ending(sign), Script::of(sign));
        if !inside || sign.is_uppercase() && small || words.last().is_some_and(|(last, _)| *last != script) {
            words.push((script, String::new()));
        }
        small = sign.is_lowercase();
        if inside && let Some((_, word)) = words.last_mut() {
            word.extend(sign.to_lowercase().filter_map(plain));
        }
    }
    let stem = |word: &str| {
        let word = word.strip_suffix('s').filter(|rest| rest.chars().count() > 2 && !rest.ends_with('s')).unwrap_or(word);
        let long = if word.starts_with(|sign| ('\u{370}'..='\u{52f}').contains(&sign)) { BENT } else { LONG };
        word.chars().take(long).collect::<String>()
    };
    // A short word stands for a thing only when it is all of it: `taxi` is no tax.
    let same = |word: &str| SAME.iter().find(|group| group.iter().any(|start| word == *start || start.chars().count() > 3 && word.starts_with(start))).map(|group| format!("={}", group[0]));
    let mut out = BTreeSet::new();
    for (script, word) in words {
        let count = word.chars().count();
        match script.piece() {
            None if count > 2 && !word.chars().all(|sign| sign.is_ascii_digit()) => _ = out.insert(same(&word).unwrap_or_else(|| stem(&word))),
            Some((least, piece)) if (least..=piece).contains(&count) => _ = out.insert(word),
            Some((_, piece)) if count > piece => {
                let signs: Vec<char> = word.chars().collect();
                out.extend(signs.windows(piece).map(|piece| piece.iter().collect::<String>()));
            }
            _ => {}
        }
    }
    out
}

/// What a user asks for, set against everything that was said before.
pub struct Request {
    words: BTreeMap<String, f64>,
}

impl Request {
    /// `before` are the stems of each earlier text. A request of two words, such
    /// as "ok, go on", is about whatever came before it, so there is none for it.
    pub fn new(asked: &str, before: Vec<BTreeSet<&String>>) -> Option<Self> {
        let asked = stems(asked);
        if asked.len() < 3 {
            return None;
        }
        let of = |word: &String| before.iter().filter(|words| words.contains(word)).count();
        // A word of every third text says what the project is about. A rarer one still tells two of them apart.
        let common = (before.len() / 3).max(6);
        let value = |count: usize| (before.len() as f64 / count as f64).ln();
        let words = asked.into_iter().filter(|word| !EMPTY.contains(&word.as_str())).map(|word| (of(&word), word)).filter(|(count, _)| (1..=common).contains(count)).map(|(count, word)| (word, value(count)));
        Some(Self { words: words.collect() })
    }

    /// How much a text has to do with the request: more for a rarer word, and 0 for none.
    pub fn shares(&self, words: &BTreeSet<String>) -> f64 {
        self.words.iter().filter(|(word, _)| words.contains(*word)).map(|(_, value)| value).sum()
    }
}

/// Whether a session's log holds a text. There it stands as JSON writes it.
pub fn heard(log: &str, text: &str) -> bool {
    serde_json::to_string(text).is_ok_and(|quoted| log.contains(&quoted[1..quoted.len() - 1]))
}

/// What a session has heard so far. OpenCode hands it over with a request, others name their log.
pub fn log(payload: &serde_json::Value) -> String {
    let own = payload["heard"].as_str().map(str::to_owned);
    own.or_else(|| std::fs::read_to_string(payload["transcript_path"].as_str()?).ok()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_found_by_their_beginning() {
        assert_eq!(stems("resetLinkExpired, the photos of a taxi!"), ["=picture", "expir", "link", "reset", "taxi", "the"].map(String::from).into());
        assert_eq!(stems("Zörpa çélûntá ŠŁĐ"), stems("zorpa celunta sld"));
        assert_eq!(stems("zőrpa"), stems("zo\u{30b}rpa"), "a mark may stand behind its letter");
        assert_eq!(stems("Αβγδεζ αβγδη"), ["αβγδ".to_owned()].into(), "Greek is cut sooner");
    }

    #[test]
    fn a_script_without_spaces_is_found_by_its_pieces() {
        let of = |text: &str| stems(text).into_iter().collect::<Vec<_>>();
        assert_eq!(of("漢字列を15 字"), ["字", "字列", "漢字"], "what is between the words says nothing");
        assert_eq!(of("カキクケcart漢字"), ["cart", "カキク", "キクケ", "漢字"], "a script ends where another begins");
        assert_eq!(of("가나다 라"), ["가나", "나다"]);
        // A word is found with something written onto its beginning.
        assert!(stems("ابجدهو").is_superset(&stems("جدهو")));
        assert_eq!(of("กข\u{e48}ฃค"), ["กขฃ", "ขฃค"], "a mark is no end of a word");
        assert_eq!((weight("กขฃ"), weight("cart")), (0.5, 1.0));
        assert_eq!((length("漢字を"), length("cart")), (6, 4));
    }

    #[test]
    fn a_rare_word_says_more_than_a_common_one() {
        let before: Vec<BTreeSet<String>> = (0..40).map(|n| stems(&format!("the cart shows row{n} {}", if n < 3 { "coupon" } else { "" }))).collect();
        let request = Request::new("Show the coupon in the cart of row7", before.iter().map(|words| words.iter().collect()).collect()).unwrap();
        assert!(request.shares(&before[7]) > request.shares(&before[1]) && request.shares(&before[1]) > 0.0);
        assert_eq!(request.shares(&before[9]), 0.0, "every text is about the cart");
        assert!(Request::new("ok, go on", Vec::new()).is_none());
    }

    #[test]
    fn a_text_is_found_in_a_log_as_json_writes_it() {
        let log = serde_json::json!({ "text": "- 2026-12-01: … Call it \"a\", never \"b\"." }).to_string();
        assert!(heard(&log, "Call it \"a\", never \"b\".") && !heard(&log, "Call it \"b\"."));
    }
}

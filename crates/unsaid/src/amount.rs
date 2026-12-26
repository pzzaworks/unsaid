//! What an answer in words amounts to: `15 minutes`, `20%` or `no more than 5`.

use std::sync::LazyLock;

use regex::Regex;

use crate::facts::Pick;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Of {
    /// In seconds.
    Time,
    /// In bytes.
    Size,
    Share,
    /// A plain number: `8k`.
    Count,
}

/// A unit, with what it may stand for: a megabyte has two sizes, and a month three.
#[derive(Debug, PartialEq)]
pub struct Unit {
    of: Of,
    sizes: &'static [f64],
    /// How the name of a value ends in it.
    names: &'static [&'static str],
    /// How else people write it. `min` ends a name that means the least.
    words: &'static [&'static str],
}

const fn unit_of(of: Of, sizes: &'static [f64], names: &'static [&'static str], words: &'static [&'static str]) -> Unit {
    Unit { of, sizes, names, words }
}

const DAY: f64 = 86_400.0;
const KIB: f64 = 1024.0;
static UNITS: [Unit; 23] = [
    unit_of(Of::Time, &[1e-9], &["nanos", "nanoseconds"], &["nanosecond", "ns"]),
    unit_of(Of::Time, &[1e-6], &["micros", "microseconds"], &["microsecond"]),
    unit_of(Of::Time, &[1e-3], &["ms", "millis", "milliseconds"], &["millisecond"]),
    unit_of(Of::Time, &[1.0], &["s", "sec", "secs", "seconds"], &["second"]),
    unit_of(Of::Time, &[60.0], &["mins", "minutes"], &["minute", "min", "m"]),
    unit_of(Of::Time, &[3600.0], &["hours", "hrs"], &["hour", "hr", "h"]),
    unit_of(Of::Time, &[DAY], &["days"], &["day", "d"]),
    unit_of(Of::Time, &[7.0 * DAY], &["weeks"], &["week"]),
    unit_of(Of::Time, &[30.0 * DAY, 31.0 * DAY, 28.0 * DAY], &["months"], &["month"]),
    unit_of(Of::Time, &[365.0 * DAY, 366.0 * DAY, 360.0 * DAY], &["years"], &["year"]),
    unit_of(Of::Size, &[1.0], &["bytes"], &["byte"]),
    unit_of(Of::Size, &[KIB, 1e3], &["kb", "kilobytes"], &["kilobyte"]),
    unit_of(Of::Size, &[KIB], &["kib"], &[]),
    unit_of(Of::Size, &[KIB * KIB, 1e6], &["mb", "megabytes"], &["megabyte"]),
    unit_of(Of::Size, &[KIB * KIB], &["mib"], &[]),
    unit_of(Of::Size, &[KIB * KIB * KIB, 1e9], &["gb", "gigabytes"], &["gigabyte"]),
    unit_of(Of::Size, &[KIB * KIB * KIB], &["gib"], &[]),
    unit_of(Of::Size, &[KIB * KIB * KIB * KIB, 1e12], &["tb"], &["terabyte", "terabytes"]),
    unit_of(Of::Share, &[1e-2], &["percent", "pct"], &["%"]),
    unit_of(Of::Share, &[1e-4], &["bps"], &[]),
    unit_of(Of::Count, &[1e3, KIB], &[], &["k"]),
    unit_of(Of::Count, &[1e3], &[], &["thousand"]),
    unit_of(Of::Count, &[1e6], &[], &["million", "m"]),
];

/// The numbers people write out, each at its own place.
pub const WORDS: [&str; 13] = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve"];

/// `m` is a minute or a million.
fn units(word: &str) -> Vec<&'static Unit> {
    UNITS.iter().filter(|unit| unit.names.contains(&word) || unit.words.contains(&word)).collect()
}

/// Whether a word is a unit, whatever it measures.
pub fn is_unit(word: &str) -> bool {
    !units(word).is_empty()
}

/// How many milliseconds a unit has, in the words of any language.
pub fn milliseconds(word: &str) -> Option<f64> {
    units(&word.to_lowercase()).into_iter().find(|unit| unit.of == Of::Time).map(|unit| unit.sizes[0] * 1000.0)
}

/// A name without the unit at its end, and that unit.
pub fn unit(question: &str) -> (&str, Option<&'static Unit>) {
    let split = question.rsplit_once(' ').and_then(|(name, last)| Some((name, UNITS.iter().find(|unit| unit.names.contains(&last))?)));
    split.map_or((question, None), |(name, unit)| (name, Some(unit)))
}

/// A number, with every unit its word may stand for.
#[derive(Debug, Clone, PartialEq)]
pub struct Amount {
    value: f64,
    units: Vec<&'static Unit>,
}

fn equal(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(b.abs())
}

impl Amount {
    /// An amount with a unit, as a text gives it. `None` for a plain number.
    pub fn new(number: &str, word: &str) -> Option<Self> {
        let value = number.parse().ok().or_else(|| WORDS.iter().position(|word| *word == number).map(|value| value as f64))?;
        Some(Self { value, units: units(word) }).filter(|amount| !amount.units.is_empty())
    }

    /// Whether a value is this amount. Where its name gives no unit, `timed`
    /// says whether it may be a time or a size at all.
    pub fn is(&self, pick: &Pick, timed: bool) -> bool {
        let Ok(value) = pick.answer.parse::<f64>() else { return false };
        let own = unit(&pick.question).1;
        self.units.iter().any(|unit| match (own, unit.of) {
            (_, Of::Count) => self.sizes(unit).any(|size| equal(value, size)),
            (Some(own), _) => own.of == unit.of && self.matches(value, own, unit, &equal),
            // "100%" says nothing about a 1.
            (None, Of::Share) => value.fract() != 0.0 && self.sizes(unit).any(|size| equal(value, size)),
            (None, _) => timed && self.unnamed(value, unit, &equal),
        })
    }

    fn sizes(&self, unit: &'static Unit) -> impl Iterator<Item = f64> {
        unit.sizes.iter().map(|size| self.value * size)
    }

    fn matches(&self, value: f64, own: &Unit, unit: &'static Unit, holds: &impl Fn(f64, f64) -> bool) -> bool {
        self.sizes(unit).any(|wanted| own.sizes.iter().any(|size| holds(value * size, wanted)))
    }

    /// `TIMEOUT = 5000` leaves the unit open, and is milliseconds or seconds.
    fn unnamed(&self, value: f64, unit: &'static Unit, holds: &impl Fn(f64, f64) -> bool) -> bool {
        self.sizes(unit).any(|size| holds(value, size) || (unit.of == Of::Time && holds(value / 1000.0, size)))
    }

    /// Whether a value that is known to be about the same thing compares to
    /// this amount. Where one of the two has no unit, every reading that makes
    /// sense of it counts: the same number is the same answer.
    fn holds(&self, value: f64, own: Option<&Unit>, holds: &impl Fn(f64, f64) -> bool) -> bool {
        let Some(own) = own else {
            // "8k" is no 8. "5 m" may well be five metres.
            let bare = self.units.is_empty() || self.units.iter().any(|unit| unit.of != Of::Count);
            return (bare && holds(value, self.value)) || self.units.iter().any(|unit| self.unnamed(value, unit, holds));
        };
        if self.units.is_empty() {
            return holds(value, self.value) || UNITS.iter().filter(|unit| unit.of == own.of).any(|unit| self.matches(value, own, unit, holds)) || (own.of == Of::Share && own.sizes.iter().any(|size| holds(value * size, self.value)));
        }
        self.units.iter().any(|unit| if unit.of == Of::Count { self.sizes(unit).any(|size| holds(value, size)) } else { unit.of == own.of && self.matches(value, own, unit, holds) })
    }
}

/// What an answer lets a value be.
#[derive(Debug, Clone, PartialEq)]
enum Wanted {
    Exactly(Amount),
    AtMost(Amount),
    AtLeast(Amount),
    Between(Amount, Amount),
}

/// An answer that a number can be compared with.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer(Vec<Wanted>);

static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"^(?:(-?(?:\d{{1,3}}(?:[ _,]\d{{3}})+\b|\d+)(?:\.\d+)?)|(half an?|half|an?|{})\b)(?:[\s-]*(%|[a-z]+))?", WORDS.join("|"))).expect("a valid pattern")
});
static BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\(([^()]*)\)").expect("a valid pattern"));
static BETWEEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(?:-|–|to\b|and\b)\s*").expect("a valid pattern"));
static OTHERWISE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*or\s+").expect("a valid pattern"));
static LESS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(?:or (?:less|fewer|lower|under|below|shorter)|at most|max(?:imum)?)\b").expect("a valid pattern"));
static MORE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(?:\+|(?:or (?:more|higher|over|above|longer)|at least|min(?:imum)?)\b)").expect("a valid pattern"));

/// The amount a text begins with, and where it ends. `10:00`, `1/3` and
/// `1.2.3` are no amounts, and neither are the letters in `2fa`.
fn amount(text: &str) -> Option<(Amount, usize)> {
    let hit = NUMBER.captures(text)?;
    let digits = hit.get(1);
    let word = hit.get(3).map(|word| (units(word.as_str()), word.end())).filter(|(units, _)| !units.is_empty());
    let value = match (digits, hit.get(2).map(|word| word.as_str())) {
        (Some(digits), _) => digits.as_str().replace(['_', ',', ' '], "").parse().ok()?,
        // "a" is one only of something that is measured.
        (None, Some(half)) if half.starts_with("half") && word.is_some() => 0.5,
        (None, Some("a" | "an")) if word.is_some() => 1.0,
        (None, name) => WORDS.iter().position(|word| Some(*word) == name)? as f64,
    };
    let end = digits.or(hit.get(2))?.end();
    if let Some((units, end)) = word {
        return Some((Amount { value, units }, end));
    }
    let mut next = text[end..].chars();
    let (first, second) = (next.next(), next.next());
    let part = matches!(first, Some(':' | '/' | '.' | '*')) && second.is_some_and(|c| c.is_ascii_digit() || c == ' ') && !(first == Some('.') && second == Some(' '));
    let letters = first.is_some_and(char::is_alphabetic) && !(first == Some('x') && !second.is_some_and(char::is_alphanumeric));
    (!part && !letters).then(|| (Amount { value, units: Vec::new() }, end))
}

/// The same for `1h 30m` and "1 hour and 30 minutes", which are one time.
fn whole(text: &str) -> Option<(Amount, usize)> {
    let (mut sum, mut end) = amount(text)?;
    let time = |amount: &Amount| amount.units.iter().find(|unit| unit.of == Of::Time).map(|unit| unit.sizes[0]);
    while let Some(size) = time(&sum) {
        let rest = text[end..].trim_start();
        let rest = rest.strip_prefix("and ").unwrap_or(rest).trim_start();
        let Some((more, length)) = amount(rest) else { break };
        let Some(smaller) = time(&more).filter(|smaller| *smaller < size) else { break };
        // Counted in the smaller unit, so that a third part can follow.
        sum = Amount { value: sum.value * size / smaller + more.value, units: more.units };
        end = text.len() - rest.len() + length;
    }
    Some((sum, end))
}

/// The first place where an amount can begin: not within a word such as `v2`.
fn start(text: &str) -> Option<usize> {
    let mut before = ' ';
    for (at, c) in text.char_indices() {
        let begins = !before.is_alphanumeric() && !matches!(before, '-' | '.' | '_' | '/');
        if begins && NUMBER.is_match(&text[at..]) && (c.is_ascii_digit() || c == '-' || amount(&text[at..]).is_some()) {
            return Some(at);
        }
        before = c;
    }
    None
}

impl Answer {
    /// `None` when no number can be held to it. The first amount counts: what
    /// follows says how often, or since when.
    pub fn read(text: &str) -> Option<Self> {
        let text = text.to_lowercase();
        let bare = BRACKETS.replace_all(&text, " ");
        let (before, rest) = bare.split_at(start(&bare)?);
        let (first, end) = whole(rest)?;
        let after = &rest[end..];
        let says = |words: &[&str]| before.split(|c: char| !c.is_alphanumeric() && c != '\'').any(|word| words.contains(&word));
        let denied = says(&["no", "not", "never", "don't", "nothing"]);
        let above = says(&["more", "longer", "higher", "over", "above", "greater", "beyond", "exceed", "larger", "bigger", "older"]) || before.contains('>');
        let below = says(&["less", "fewer", "lower", "under", "below", "shorter", "smaller"]) || before.contains('<');
        let most = says(&["most", "up", "max", "maximum", "within"]) || LESS.is_match(after);
        let least = says(&["least", "min", "minimum", "from"]) || MORE.is_match(after);
        let follows = |link: &Regex| link.find(after).and_then(|link| whole(&after[link.end()..]).map(|(amount, length)| (amount, link.end() + length)));
        let range = follows(&BETWEEN).filter(|_| !after.trim_start().starts_with("and") || says(&["between"]));
        if let Some((last, end)) = range {
            // `2026-01-02` is a day.
            let day = after[end..].starts_with('-');
            let first = if first.units.is_empty() { Amount { units: last.units.clone(), ..first } } else { first };
            return (!day && !denied).then(|| Self(vec![Wanted::Between(first, last)]));
        }
        let one = match () {
            () if denied && above || !denied && (below || most) => Wanted::AtMost(first),
            () if denied && below || !denied && (above || least) => Wanted::AtLeast(first),
            // "not 3" leaves everything else open.
            () if denied => return None,
            () => Wanted::Exactly(first),
        };
        let other = follows(&OTHERWISE).map(|(amount, _)| amount).filter(|_| matches!(one, Wanted::Exactly(_)));
        // `900000 (15 minutes)` says the same twice, `5 (3 before)` does not.
        let twice = BRACKETS.captures(&text).and_then(|hit| whole(hit[1].trim())).map(|(amount, _)| amount);
        let twice = twice.filter(|same| matches!(&one, Wanted::Exactly(first) if first.units.is_empty() && !same.units.is_empty() && UNITS.iter().any(|unit| same.units.iter().any(|own| own.of == unit.of && same.matches(first.value, unit, own, &equal)))));
        Some(Self([one].into_iter().chain(other.into_iter().chain(twice).map(Wanted::Exactly)).collect()))
    }

    /// Whether a value is what this answer asks for. `named` is the unit in
    /// the name the answer was given under.
    pub fn allows(&self, pick: &Pick, named: Option<&'static Unit>) -> bool {
        let Ok(value) = pick.answer.parse::<f64>() else { return false };
        let own = unit(&pick.question).1;
        let holds = |amount: &Amount, how: &dyn Fn(f64, f64) -> bool| match named.filter(|_| amount.units.is_empty()) {
            Some(named) => Amount { value: amount.value, units: vec![named] }.holds(value, own, &how),
            None => amount.holds(value, own, &how),
        };
        let most = |value: f64, wanted: f64| value >= 0.0 && (value < wanted || equal(value, wanted));
        let least = |value: f64, wanted: f64| value > wanted || equal(value, wanted);
        self.0.iter().any(|wanted| match wanted {
            Wanted::Exactly(amount) => holds(amount, &equal),
            Wanted::AtMost(amount) => holds(amount, &most),
            Wanted::AtLeast(amount) => holds(amount, &least),
            Wanted::Between(first, last) => holds(first, &least) && holds(last, &most),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allows(answer: &str, name: &str, value: &str) -> bool {
        let answer = Answer::read(answer).unwrap_or_else(|| panic!("{answer} is no amount"));
        answer.allows(&Pick { question: name.into(), answer: value.into() }, None)
    }

    #[test]
    fn equal_amounts_are_equal() {
        for (answer, name, value) in [
            ("2 weeks", "retention window days", "14"),
            ("1 week", "grace period ms", "604800000"),
            ("a week", "grace period days", "7"),
            ("1.5 hours", "session length minutes", "90"),
            ("half an hour", "session length", "1800"),
            ("1 hour and 30 minutes", "session length ms", "5400000"),
            ("1h30m", "session length seconds", "5400"),
            ("1 year", "retention days", "365"),
            ("3 months", "retention days", "90"),
            ("20%", "vat rate", "0.2"),
            ("20%", "vat rate", "20"),
            ("20 percent", "vat rate bps", "2000"),
            ("0.2", "vat rate percent", "20"),
            ("8k", "max tokens", "8000"),
            ("8k tokens", "max tokens", "8192"),
            ("2 million", "max rows", "2000000"),
            ("10 MB", "max upload size", "10000000"),
            ("10 MB", "max upload size", "10485760"),
            ("10 MB", "max upload size kb", "10240"),
            ("10 MiB", "max upload size mb", "10"),
            // The code leaves the unit open, and has the same number.
            ("15 minutes", "lock window", "15"),
            ("30", "request timeout ms", "30000"),
            ("$5", "max price", "5"),
            ("5 m", "max distance", "5"),
            ("about 5.", "max retries", "5"),
            ("5 retries", "max retries", "5"),
            ("five", "max retries", "5"),
            ("1,000,000 rows", "max rows", "1000000"),
            ("-1", "max retries", "-1"),
            ("100 requests per 15 minutes", "rate limit", "100"),
            ("900000 (15 minutes)", "lock seconds", "900"),
            ("3 or 5", "max retries", "5"),
        ] {
            assert!(allows(answer, name, value), "{answer} is {name} = {value}");
        }
        for (answer, name, value) in [
            ("2 weeks", "retention window days", "2"),
            ("15 minutes", "lock ms", "15"),
            ("15 minutes", "lock window", "900001"),
            ("1h30m", "session length seconds", "3600"),
            ("10 MiB", "max upload size", "10000000"),
            ("20%", "vat rate", "0.25"),
            ("8k", "max tokens", "8"),
            ("8k", "max tokens", "8500"),
            ("5, was 3 before", "max retries", "3"),
            ("5 (3 before)", "max retries", "3"),
            ("100 requests per 15 minutes", "rate limit", "15"),
            ("5 minutes", "max size mb", "5"),
        ] {
            assert!(!allows(answer, name, value), "{answer} is not {name} = {value}");
        }
    }

    #[test]
    fn an_answer_may_leave_room() {
        for (answer, fits, too_much) in [
            ("no more than 5", &["5", "3", "0"][..], &["6", "-1"][..]),
            ("never more than 5", &["5"], &["6"]),
            ("at most 5", &["5", "2"], &["6"]),
            ("up to 5 times", &["5"], &["6"]),
            ("< 5", &["4"], &["6"]),
            ("5 or fewer", &["5", "4"], &["6"]),
            ("at least 3", &["3", "9"], &["2"]),
            ("no less than 3", &["3", "9"], &["2"]),
            ("3+", &["3", "4"], &["2"]),
            ("3 or more", &["3", "4"], &["2"]),
            ("3-5", &["3", "4", "5"], &["2", "6"]),
            ("between 3 and 5", &["4"], &["2", "6"]),
            ("3 to 5", &["4"], &["6"]),
        ] {
            assert!(fits.iter().all(|value| allows(answer, "max retries", value)), "{answer}");
            assert!(!too_much.iter().any(|value| allows(answer, "max retries", value)), "{answer}");
        }
        assert!(allows("at most 10 seconds", "max wait ms", "9000") && !allows("at most 10 seconds", "max wait ms", "11000"));
        assert!(allows("5-10 seconds", "max wait ms", "7000") && !allows("5-10 seconds", "max wait ms", "4000"));
    }

    #[test]
    fn what_is_no_amount_is_not_compared() {
        for text in ["", "per account", "v2", "utf-8", "sha256", "10:00-18:00", "1/3", "1.2.3", "2026-01-02", "2fa", "not 3", "anything but no 3", "a lot", "half of it", "EUR"] {
            assert_eq!(Answer::read(text), None, "{text}");
        }
    }

    #[test]
    fn a_name_ends_in_its_unit() {
        let name = |question| unit(question).0;
        assert_eq!([name("lock ms"), name("max upload size mb"), name("vat rate percent")], ["lock", "max upload size", "vat rate"]);
        // A limit per day is no number of days, and `min` is the least.
        assert_eq!([name("max mails per day"), name("retries min"), name("days")], ["max mails per day", "retries min", "days"]);
    }
}

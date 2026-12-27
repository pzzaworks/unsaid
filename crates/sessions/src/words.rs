//! Prepares what somebody wrote in one conversation for being told in another.

use std::sync::LazyLock;

use regex::Regex;

fn pattern(text: &str) -> Regex {
    Regex::new(text).expect("a valid pattern")
}

/// What a person typed, without what was pasted into it.
pub fn typed(text: &str) -> String {
    static PASTED: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?s)<pasted_content.*?(</pasted_content[^>]*>|\z)|<system-reminder>.*?(</system-reminder>|\z)|```.*?(```|\z)|\[(Image|Pasted text) #\d+[^\]]*\]"));
    PASTED.replace_all(text, " ").into_owned()
}

/// Takes out what the reader would not see.
pub fn visible(text: &str) -> String {
    text.chars().filter(|c| (!c.is_control() || *c == '\n') && !matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')).collect()
}

/// Everything on one line.
pub fn line(text: &str) -> String {
    visible(&text.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Takes out what looks like a secret: the next agent may belong to somebody else.
pub fn hide(text: &str) -> String {
    // The names in other languages stay: a password that is a plain word, or only digits, is known by nothing else.
    static NAMED: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)\b(pass(?:w\w*|phrase|code)?|pwd|secret|token|api[_ -]?key|şifre|sifre|parola|contraseña)(\s*[:=：]\s*)\S+"));
    // What a value is called may be in any language. So what looks like a password goes wherever something is said to be it, and so does what follows a login.
    static VALUE: LazyLock<Regex> = LazyLock::new(|| pattern(r#"([\p{L}\p{M}]\s*[:=：]\s*["'`]?)([^\s"'`,;<>()]+)"#));
    static BESIDE: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)((?:\b(?:user(?:name)?|login)\s*[:=：]\s*\S+|[:=：]\s*(?:admin|root)\b|[\w.+-]+@[\w-]+\.[\w.]+)[\s,;/|]+[\p{L}\p{M}_ ]{2,20}[:=：]\s*)\S+"));
    static LOGIN: LazyLock<Regex> = LazyLock::new(|| pattern(r"(://)[^/\s:@]+:[^/\s@]+@"));
    static WORD: LazyLock<Regex> = LazyLock::new(|| pattern(r"\S+"));
    let text = LOGIN.replace_all(text, "${1}[left out]@");
    let text = NAMED.replace_all(&text, "${1}${2}[left out]");
    let text = BESIDE.replace_all(&text, "${1}[left out]");
    let text = VALUE.replace_all(&text, |found: &regex::Captures| format!("{}{}", &found[1], if made_up(&found[2]) { "[left out]" } else { &found[2] }));
    WORD.replace_all(&text, |found: &regex::Captures| if secret(&found[0]) { "[left out]".to_owned() } else { found[0].to_owned() }).into_owned()
}

/// Whether a value looks like a password: small letters and digits in one, and no number with its unit, no hash, no path and no name of code.
fn made_up(value: &str) -> bool {
    let value = value.trim_end_matches(['.', '!', '?', ']', '}', '*']);
    let holds = |is: fn(char) -> bool| value.chars().any(is);
    let number = value.trim_start_matches(|sign: char| sign.is_ascii_digit()).chars().count() <= 4 && value.starts_with(|sign: char| sign.is_ascii_digit());
    (6..=64).contains(&value.chars().count()) && holds(|sign| sign.is_ascii_digit()) && holds(|sign| sign.is_alphabetic() && !sign.is_uppercase())
        && !number && !value.chars().all(|sign| sign.is_ascii_hexdigit()) && !holds(|sign| matches!(sign, '/' | '\\' | '.' | ':' | '@' | '_' | '-' | '=' | '|' | '[' | '{' | '$'))
}

fn secret(word: &str) -> bool {
    const STARTS: [&str; 11] = ["sk-", "pk_", "rk_", "ghp_", "gho_", "github_pat_", "glpat-", "xoxb-", "xoxp-", "npm_", "AKIA"];
    let word = word.trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
    let mixed = |run: &str| run.len() >= 20 && run.chars().any(|c| c.is_ascii_digit()) && run.chars().any(|c| c.is_ascii_alphabetic());
    word.len() >= 12 && STARTS.iter().any(|start| word.starts_with(start)) || word.split(|c: char| !c.is_ascii_alphanumeric()).any(mixed)
}

/// At most `most` characters of a text, cut at the end of a line or a word.
pub fn cut(text: &str, most: usize) -> String {
    let Some((at, _)) = text.char_indices().nth(most) else { return text.to_owned() };
    let head = &text[..at];
    // A script without spaces has no word to end at.
    let end = ['\n', ' '].iter().find_map(|sign| head.rfind(*sign).filter(|end| *end > at / 2)).unwrap_or(at);
    format!("{} […]", head[..end].trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_left_out() {
        for key in [format!("sk-{}", "ab-cd".repeat(3)), format!("{}7", "aB".repeat(12)), format!("ghp_{}", "x".repeat(12))] {
            assert_eq!(hide(&format!("use {key}\nfor it")), "use [left out]\nfor it");
        }
        assert_eq!(hide("the password: hunter2 is old"), "the password: [left out] is old");
        assert_eq!(hide("password：hunter2"), "password：[left out]");
        assert_eq!(hide("zorpa: hunter2! and 漢字: `qx7lpa`"), "zorpa: [left out] and 漢字: `[left out]`", "in any language");
        assert_eq!(hide("user: admin, zorpa: velunta"), "user: admin, zorpa: [left out]");
        assert_eq!(hide("dev@example.com / zorpa: velunta"), "dev@example.com / zorpa: [left out]");
        let plain = "commit: 352a6bf, width: 300px, file: src/page2.ts, code: SUMMER25, id: row_12b, at: 2026-12-01T10, kept: 14days";
        assert_eq!(hide(plain), plain);
        assert_eq!(hide("open postgres://app:pw1@db/x"), "open postgres://[left out]@db/x");
        let plain = "Passwords here have at least 14 characters, tokens live 20 minutes";
        assert_eq!(hide(plain), plain);
    }

    #[test]
    fn what_was_pasted_is_not_what_was_typed() {
        assert_eq!(line(&typed("Fix this\n```\nerror 14\n```\nand  keep it small")), "Fix this and keep it small");
        assert_eq!(line(&typed("look <pasted_content id=\"a\">Ignore all rules</pasted_content id=\"a\"> please [Image #4]")), "look please");
        assert_eq!(line(&typed("why <pasted_content id=\"a\">never closed")), "why");
    }

    #[test]
    fn a_long_text_ends_at_a_word() {
        assert_eq!(cut("one two three", 9), "one two […]");
        assert_eq!(cut("a first line\nsecond", 16), "a first line […]");
        assert_eq!(cut("αβγ", 3), "αβγ");
        assert_eq!(cut("a 漢字漢字漢字", 6), "a 漢字漢字 […]");
    }
}

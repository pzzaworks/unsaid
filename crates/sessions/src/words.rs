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
    static NAMED: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)\b(pass(?:word|wd|phrase)?|secret|token|api[_ -]?key|şifre|sifre|parola|passwort|contraseña)(\s*[:=]\s*)\S+"));
    static LOGIN: LazyLock<Regex> = LazyLock::new(|| pattern(r"(://)[^/\s:@]+:[^/\s@]+@"));
    static WORD: LazyLock<Regex> = LazyLock::new(|| pattern(r"\S+"));
    let text = LOGIN.replace_all(text, "${1}[left out]@");
    let text = NAMED.replace_all(&text, "${1}${2}[left out]");
    WORD.replace_all(&text, |found: &regex::Captures| if secret(&found[0]) { "[left out]".to_owned() } else { found[0].to_owned() }).into_owned()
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
    let end = head.rfind('\n').filter(|end| *end > at / 2).or_else(|| head.rfind(' ')).unwrap_or(at);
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
        assert_eq!(cut("çok", 3), "çok");
    }
}

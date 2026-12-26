//! Finds the comments in code. What stands in one is an example or a note, and
//! decides nothing.

use std::ops::Range;

/// How a language writes its comments.
#[derive(Clone, Copy)]
struct Style {
    /// What opens a comment that ends with its line.
    line: &'static [&'static str],
    /// What opens a longer one, and what closes it.
    block: &'static [(&'static str, &'static str)],
    /// Whether a text in three quotes that stands alone is a comment too.
    docs: bool,
    /// The quotes whose text may run over many lines.
    long: &'static [u8],
}

const SLASHES: Style = Style { line: &["//"], block: &[("/*", "*/")], docs: false, long: b"`" };
const HASH: Style = Style { line: &["#"], block: &[], docs: false, long: b"" };
const DASHES: Style = Style { line: &["--"], block: &[("/*", "*/")], docs: false, long: b"" };

fn style(file: &str) -> Style {
    let name = file.rsplit('/').next().unwrap_or(file);
    // `Dockerfile`, `.envrc` and scripts such as `bin/deploy` have no ending.
    let Some((_, ending)) = name.rsplit_once('.').filter(|(own, _)| !own.is_empty() && !["Dockerfile.", "Makefile.", ".env."].iter().any(|start| name.starts_with(start))) else { return HASH };
    match ending.to_lowercase().as_str() {
        "py" | "pyi" | "ex" | "exs" => Style { docs: true, ..HASH },
        "sh" | "bash" | "zsh" | "fish" | "ksh" | "bats" | "rb" | "rake" | "pl" | "pm" | "r" | "jl" | "cr" | "nim" | "ps1" | "psm1" | "mk" | "cmake" | "awk" | "graphql" | "gql" | "bzl" | "env" | "properties" => HASH,
        "conf" | "cfg" | "ini" => Style { line: &["#", ";"], ..HASH },
        "tf" | "hcl" | "nix" => Style { line: &["#", "//"], ..SLASHES },
        "php" => Style { line: &["//", "#"], long: b"\"'", ..SLASHES },
        "rs" => Style { long: b"\"", ..SLASHES },
        "sql" => DASHES,
        "lua" => Style { block: &[("--[[", "]]")], ..DASHES },
        "hs" | "elm" | "purs" => Style { block: &[("{-", "-}")], ..DASHES },
        "clj" | "cljs" | "lisp" | "el" | "scm" | "rkt" => Style { line: &[";"], ..HASH },
        "erl" | "hrl" => Style { line: &["%"], ..HASH },
        "html" | "htm" | "xml" | "vue" | "svelte" | "astro" => Style { block: &[("<!--", "-->"), ("/*", "*/")], ..SLASHES },
        _ => SLASHES,
    }
}

/// Finds what closes something, and remembers what nothing closes any more.
struct Closing<'a> {
    code: &'a str,
    lost: Vec<&'static str>,
}

impl Closing<'_> {
    /// Where the text behind `mark` begins, or `None` when it never comes.
    fn after(&mut self, from: usize, mark: &'static str) -> Option<usize> {
        if self.lost.contains(&mark) {
            return None;
        }
        let end = self.code[from..].find(mark).map(|at| from + at + mark.len());
        if end.is_none() {
            self.lost.push(mark);
        }
        end
    }
}

/// Every comment of a file, or of a piece of it, in order.
pub fn comments(file: &str, code: &str) -> Vec<Range<usize>> {
    let style = style(file);
    let rust = file.ends_with(".rs");
    let bytes = code.as_bytes();
    let mut closing = Closing { code, lost: Vec::new() };
    let mut out = Vec::new();
    let mut line = 0;
    let mut at = 0;
    while at < bytes.len() {
        let before = &bytes[line..at];
        match bytes[at] {
            b'\n' => {
                at += 1;
                line = at;
                continue;
            }
            // `\"` opens nothing, and neither does `\/*` in a pattern.
            b'\\' => {
                at += if bytes.get(at + 1) == Some(&b'\n') { 1 } else { 2 };
                continue;
            }
            quote @ (b'"' | b'\'' | b'`') => {
                let (end, note) = quoted(&style, rust, bytes, before, at, quote, &mut closing);
                if note {
                    out.push(at..end);
                } else {
                    out.extend(remarks(&style, code, at..end));
                }
                line = bytes[at..end].iter().rposition(|byte| *byte == b'\n').map_or(line, |last| at + last + 1);
                at = end;
                continue;
            }
            b'/' if style.long == b"`" => {
                if let Some(end) = pattern(bytes, before, at) {
                    at = end;
                    continue;
                }
            }
            _ => {}
        }
        // One that is never closed opens nothing: it is a pattern of a path.
        let block = style.block.iter().find(|(open, _)| bytes[at..].starts_with(open.as_bytes()));
        if let Some(end) = block.and_then(|(open, close)| closing.after(at + open.len(), close)) {
            out.push(at..end);
            line = bytes[at..end].iter().rposition(|byte| *byte == b'\n').map_or(line, |last| at + last + 1);
            at = end;
            continue;
        }
        if style.line.iter().any(|mark| opens(mark, bytes, at, style.docs)) || (bytes[at] == b'*' && continues(&style, before, bytes.get(at + 1))) {
            let end = bytes[at..].iter().position(|byte| *byte == b'\n').map_or(bytes.len(), |length| at + length);
            out.push(at..end);
            at = end;
            continue;
        }
        at += 1;
    }
    out
}

/// Whether a comment that ends with the line begins here. Python takes its
/// mark `anywhere`, a shell only where a word could begin.
fn opens(mark: &str, bytes: &[u8], at: usize, anywhere: bool) -> bool {
    if !bytes[at..].starts_with(mark.as_bytes()) {
        return false;
    }
    let before = at.checked_sub(1).map(|before| bytes[before]);
    let apart = before.is_none_or(|byte| byte.is_ascii_whitespace() || b";)]},".contains(&byte));
    match mark {
        // What follows `https://` is an address.
        "//" => before != Some(b':'),
        "--" => before != Some(b'-'),
        // `#[Attribute]` is code, and so is `${#list}`.
        "#" => (apart || anywhere) && bytes.get(at + 1) != Some(&b'['),
        _ => apart,
    }
}

/// The lines in a long text that are comments themselves: it holds sample code.
fn remarks(style: &Style, code: &str, text: Range<usize>) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut at = text.start;
    for line in code[text].split_inclusive('\n') {
        let own = line.trim_start();
        // The first line begins with the quote.
        if style.line.iter().any(|mark| own.starts_with(mark)) {
            out.push(at + line.len() - own.len()..at + line.trim_end().len());
        }
        at += line.len();
    }
    out
}

/// Whether the line goes on with a comment that began above: an edit may bring
/// only the middle of one.
fn continues(style: &Style, before: &[u8], next: Option<&u8>) -> bool {
    style.block.contains(&("/*", "*/")) && before.iter().all(u8::is_ascii_whitespace) && next.is_none_or(u8::is_ascii_whitespace)
}

/// Where the text in quotes that begins at `at` ends, and whether it is a
/// comment. A quote that nothing closes is only a sign, as in `don't`.
fn quoted(style: &Style, rust: bool, bytes: &[u8], before: &[u8], at: usize, quote: u8, closing: &mut Closing) -> (usize, bool) {
    let three = match quote {
        b'"' => "\"\"\"",
        b'\'' if style.docs => "'''",
        _ => "",
    };
    if !three.is_empty() && bytes[at..].starts_with(three.as_bytes()) {
        let before = before.trim_ascii();
        let alone = style.docs && (before.iter().all(|byte| b"rRuUbB".contains(byte)) || (before.starts_with(b"@") && before.ends_with(b"doc")));
        return closing.after(at + 3, three).map_or((at + 3, false), |end| (end, alone));
    }
    if rust && quote == b'"' && let Some(end) = raw(before).and_then(|mark| closing.after(at + 1, mark)) {
        return (end, false);
    }
    if rust && quote == b'\'' {
        // `'"'` is a letter and `'a` a lifetime.
        let letter = if bytes.get(at + 1) == Some(&b'\\') { 4 } else { 3 };
        return (if bytes.get(at + letter - 1) == Some(&b'\'') { at + letter } else { at + 1 }, false);
    }
    let long = style.long.contains(&quote);
    let mut end = at + 1;
    while let Some(byte) = bytes.get(end).filter(|byte| long || **byte != b'\n') {
        match *byte {
            b'\\' => end += 2,
            byte if byte == quote => return (end + 1, false),
            _ => end += 1,
        }
    }
    (at + 1, false)
}

/// Where a pattern such as `/["`]/` ends. Its quotes are only signs.
fn pattern(bytes: &[u8], before: &[u8], at: usize) -> Option<usize> {
    let before = before.trim_ascii_end();
    let begins = before.ends_with(b"return") || before.last().is_some_and(|byte| b"(,=:[!&|?{;".contains(byte));
    if !begins || matches!(bytes.get(at + 1), Some(b'/' | b'*')) {
        return None;
    }
    let mut set = false;
    let mut end = at + 1;
    while let Some(byte) = bytes.get(end).filter(|byte| **byte != b'\n') {
        match byte {
            b'\\' => end += 1,
            b'[' => set = true,
            b']' => set = false,
            b'/' if !set => return Some(end + 1),
            _ => {}
        }
        end += 1;
    }
    None
}

/// What closes the raw text that `r#"` opens.
fn raw(before: &[u8]) -> Option<&'static str> {
    [("r##", "\"##"), ("r#", "\"#"), ("r", "\"")].into_iter().find(|(open, _)| before.ends_with(open.as_bytes())).filter(|(open, _)| before.len() == open.len() || !before[before.len() - open.len() - 1].is_ascii_alphanumeric()).map(|(_, close)| close)
}

/// Whether a place lies in one of the comments.
pub fn within(comments: &[Range<usize>], at: usize) -> bool {
    let next = comments.partition_point(|comment| comment.start <= at);
    next > 0 && at < comments[next - 1].end
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found<'a>(file: &str, code: &'a str) -> Vec<&'a str> {
        comments(file, code).into_iter().map(|comment| &code[comment]).collect()
    }

    #[test]
    fn each_language_has_its_own_comments() {
        for (file, code, wanted) in [
            ("a.ts", "f(); // one\n/* two\n three */ g();\n#maxRetries = 3;\n", &["// one", "/* two\n three */"][..]),
            ("a.ts", "const u = \"https://a.b\"; // c\nglob('src/*'); x = `// a\n/* b`; // d\n", &["// c", "// d"]),
            ("a.ts", "<a>https://a.b</a>\nconst p = /\\/*\\/\\//; // e\n", &["// e"]),
            ("a.ts", "a(/[\"`/]/g); // f\nb = c / d; // `\n", &["// f", "// `"]),
            ("a.ts", " * middle\n */\nb * c;\n", &["* middle"]),
            ("a.rs", "#[arg(x = 3)]\nfn f<'a>(c: char) { c == '\"' } // one\nlet s = r#\"a \" // \"#; // two\nlet t = \"a\n/* b\"; /* c */\n", &["// one", "// two", "/* c */"]),
            ("a.py", "x = 5 // 2  # one\ns = '#2'\ndef f():\n    \"\"\"Two.\"\"\"\n    q = \"\"\"# no\n\"\"\"\n", &["# one", "\"\"\"Two.\"\"\""]),
            ("a.py", "x = 3#one\nu = {}[1] # [two]\n", &["#one", "# [two]"]),
            ("a.ex", "  @moduledoc \"\"\"\n  one\n  \"\"\"\n  @text \"\"\"\n  two\n  \"\"\"\n", &["\"\"\"\n  one\n  \"\"\""]),
            (".env-example", "# A=http://a.b:1\nB=2\n", &["# A=http://a.b:1"]),
            ("a.ts", "a = `x\n  // one\n  b = 2; // two\n`; // f\n", &["// one", "// f"]),
            (".env.local", "A=1 # one\nB=https://a.b//c\n", &["# one"]),
            ("a.sh", "case $1 in\n  /*) d=${#1} ;; # one\nesac\ncurl https://a.b//c\necho don't # two\n", &["# one", "# two"]),
            ("Dockerfile", "ARG A=/*\n# one\n", &["# one"]),
            ("a.sql", "select '--'; -- one\n/* two */\n", &["-- one", "/* two */"]),
            ("a.lua", "--[[ one\n two ]] x = 1 -- three\n", &["--[[ one\n two ]]", "-- three"]),
            ("a.php", "#[Route]\n$a = 1; # one\n// two\n", &["# one", "// two"]),
            ("a.vue", "<!-- one -->\n<script>\n// two\n", &["<!-- one -->", "// two"]),
            ("a.ini", "; one\na = 1 # two\n", &["; one", "# two"]),
        ] {
            assert_eq!(found(file, code), wanted, "{file}: {code}");
        }
    }

    #[test]
    fn what_nothing_closes_hides_nothing() {
        assert_eq!(found("a.ts", "path/*\nconst a = 1; // b\n"), ["// b"]);
        assert_eq!(found("a.py", "'''\nMAX = 3\n"), [""; 0]);
        // Looking for the end of each would take minutes.
        assert!(found("a.ts", &"/* a\n".repeat(200_000)).is_empty());
    }

    #[test]
    fn letters_of_any_alphabet_are_passed_over() {
        assert_eq!(found("a.ts", "\\é 'ü' \"ş\" // ğ\n"), ["// ğ"]);
        let comments = comments("a.ts", "a /* b */ c // d");
        assert_eq!([0, 2, 8, 9, 12].map(|at| within(&comments, at)), [false, true, true, false, true]);
    }
}

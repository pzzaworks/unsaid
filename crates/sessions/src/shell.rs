//! Just enough shell to know what an agent's command line meant: which simple
//! commands it ran, from which folder, and which files its heredocs wrote.

/// A simple command: its words, and the folder a preceding `cd` moved to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Simple {
    pub words: Vec<String>,
    pub cd: Option<String>,
    /// Whether it reads another command's output rather than files.
    pub piped: bool,
}

/// A file written with `cat > file <<EOF` or `tee file <<EOF`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heredoc {
    pub path: String,
    pub body: String,
    pub cd: Option<String>,
}

/// Splits a script into simple commands and the files its heredocs write.
pub fn parse(script: &str) -> (Vec<Simple>, Vec<Heredoc>) {
    let (code, bodies) = lift_heredocs(script);
    let mut commands = Vec::new();
    let mut files = Vec::new();
    let mut cd: Option<String> = None;
    for (raw, piped) in split_commands(&code) {
        let words = words(&raw);
        if words.is_empty() {
            continue;
        }
        if words[0] == "cd" {
            if let Some(target) = words.get(1) {
                cd = Some(join(cd.as_deref(), target));
            }
            continue;
        }
        if let Some(index) = heredoc_index(&words)
            && let Some(path) = heredoc_target(&words)
            && let Some(body) = bodies.get(index)
        {
            files.push(Heredoc { path, body: body.clone(), cd: cd.clone() });
            continue;
        }
        commands.push(Simple { words, cd: cd.clone(), piped });
    }
    (commands, files)
}

/// `base/path`, unless `path` is already absolute.
pub fn join(base: Option<&str>, path: &str) -> String {
    match base {
        Some(base) if !path.starts_with(['/', '~']) => {
            format!("{}/{}", base.trim_end_matches('/'), path.trim_start_matches("./"))
        }
        _ => path.to_owned(),
    }
}

// A heredoc's body is replaced by a numbered marker word so its text is never
// taken for commands.
const MARK: &str = "\u{1}heredoc";

fn heredoc_index(words: &[String]) -> Option<usize> {
    words.iter().find_map(|word| word.strip_prefix(MARK)?.parse().ok())
}

fn heredoc_target(words: &[String]) -> Option<String> {
    let redirect = words.iter().enumerate().find_map(|(at, word)| {
        if word == ">" || word == ">>" {
            return words.get(at + 1).cloned();
        }
        let rest = word.strip_prefix(">>").or_else(|| word.strip_prefix('>'))?;
        (!rest.is_empty() && !rest.starts_with('&')).then(|| rest.to_owned())
    });
    match words[0].as_str() {
        "cat" => redirect,
        "tee" => words[1..].iter().find(|word| !word.starts_with(['-', '>', '\u{1}'])).cloned(),
        _ => None,
    }
}

fn lift_heredocs(script: &str) -> (String, Vec<String>) {
    let mut code = String::with_capacity(script.len());
    let mut bodies = Vec::new();
    let mut lines = script.lines();
    while let Some(line) = lines.next() {
        let Some((before, delimiter, after)) = heredoc_start(line) else {
            code.push_str(line);
            code.push('\n');
            continue;
        };
        let mut body = String::new();
        for inner in lines.by_ref() {
            if inner.trim() == delimiter {
                break;
            }
            body.push_str(inner);
            body.push('\n');
        }
        code.push_str(&format!("{before} {MARK}{} {after}\n", bodies.len()));
        bodies.push(body);
    }
    (code, bodies)
}

fn heredoc_start(line: &str) -> Option<(&str, String, &str)> {
    let at = line.find("<<")?;
    let rest = &line[at + 2..];
    if rest.starts_with('<') {
        return None;
    }
    let trimmed = rest.trim_start_matches('-').trim_start();
    let (delimiter, after) = match trimmed.chars().next()? {
        quote @ ('\'' | '"') => {
            let end = trimmed[1..].find(quote)?;
            (&trimmed[1..=end], &trimmed[end + 2..])
        }
        _ => {
            let end = trimmed
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(trimmed.len());
            (&trimmed[..end], &trimmed[end..])
        }
    };
    let valid = !delimiter.is_empty() && !delimiter.starts_with(|c: char| c.is_ascii_digit());
    valid.then(|| (&line[..at], delimiter.to_owned(), after))
}

fn split_commands(code: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut piped = false;
    let mut chars = code.chars().peekable();
    while let Some(c) = chars.next() {
        if let Some(open) = quote {
            current.push(c);
            if c == '\\' && open == '"' {
                current.extend(chars.next());
            } else if c == open {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' => {
                quote = Some(c);
                current.push(c);
            }
            '\\' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                } else {
                    current.push(c);
                    current.extend(chars.next());
                }
            }
            '#' if current.is_empty() || current.ends_with(char::is_whitespace) => {
                while chars.peek().is_some_and(|next| *next != '\n') {
                    chars.next();
                }
            }
            '&' if current.ends_with('>') || chars.peek() == Some(&'>') => current.push(c),
            ';' | '\n' | '&' | '|' => {
                let double = chars.peek() == Some(&c);
                if double {
                    chars.next();
                }
                out.push((std::mem::take(&mut current), piped));
                piped = c == '|' && !double;
            }
            _ => current.push(c),
        }
    }
    out.push((current, piped));
    out.retain(|(text, _)| !text.trim().is_empty());
    out
}

fn words(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut started = false;
    let mut quote: Option<char> = None;
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        match quote {
            Some(open) if c == open => quote = None,
            Some('"') if c == '\\' => match chars.next() {
                Some(next @ ('"' | '\\' | '$' | '`')) => current.push(next),
                Some(next) => {
                    current.push('\\');
                    current.push(next);
                }
                None => {}
            },
            Some(_) => current.push(c),
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    started = true;
                }
                '\\' => {
                    current.extend(chars.next());
                    started = true;
                }
                c if c.is_whitespace() => {
                    if started || !current.is_empty() {
                        out.push(std::mem::take(&mut current));
                        started = false;
                    }
                }
                _ => current.push(c),
            },
        }
    }
    if started || !current.is_empty() {
        out.push(current);
    }
    // Leading assignments and shell keywords are not the command.
    let skip = out
        .iter()
        .take_while(|word| {
            matches!(word.as_str(), "then" | "do" | "else" | "if" | "while" | "time" | "(" | "{" | "!" | "sudo" | "command")
                || word.split_once('=').is_some_and(|(name, _)| {
                    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                })
        })
        .count();
    out.drain(..skip);
    if let Some(first) = out.first_mut() {
        *first = first.trim_start_matches(['(', '{']).to_owned();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_cd_and_pipes() {
        let (commands, _) = parse("cd web && rg -n 'a | b' src | head -5; ls app");
        assert_eq!(commands.len(), 3);
        assert_eq!(commands[0].words, ["rg", "-n", "a | b", "src"]);
        assert_eq!(commands[0].cd.as_deref(), Some("web"));
        assert!(commands[1].piped);
        assert!(!commands[2].piped);
    }

    #[test]
    fn heredoc_bodies_are_files_not_commands() {
        let (commands, files) = parse("cd app\ncat > src/a.ts <<'EOF'\nrm -rf nope\nconst a = 1;\nEOF\necho done");
        assert_eq!(files, [Heredoc { path: "src/a.ts".into(), body: "rm -rf nope\nconst a = 1;\n".into(), cd: Some("app".into()) }]);
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].words[0], "echo");
    }

    #[test]
    fn keeps_redirections_whole() {
        let (commands, _) = parse("cargo test 2>&1 | tail -3");
        assert_eq!(commands[0].words, ["cargo", "test", "2>&1"]);
    }

    #[test]
    fn a_shift_is_not_a_heredoc() {
        let (commands, files) = parse("echo $((1 << 4))\nls");
        assert!(files.is_empty());
        assert_eq!(commands.last().unwrap().words, ["ls"]);
    }
}

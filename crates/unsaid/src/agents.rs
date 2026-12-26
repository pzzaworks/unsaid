//! How each coding agent is started without a terminal.

use std::path::PathBuf;

pub const PROMPT: &str = "{prompt}";

pub struct Agent {
    pub id: &'static str,
    pub command: &'static [&'static str],
    /// Run end to end with this tool. The others follow their vendor's flags.
    pub proven: bool,
}

const fn agent(id: &'static str, command: &'static [&'static str]) -> Agent {
    Agent { id, command, proven: false }
}

// Where an agent can accept edits without also dropping its sandbox, that
// mode is used: the copy it works in is disposable, the machine is not.
pub const AGENTS: &[Agent] = &[
    Agent { id: "claude", command: &["claude", "-p", "--permission-mode", "acceptEdits", PROMPT], proven: true },
    Agent { id: "codex", command: &["codex", "exec", "--sandbox", "workspace-write", PROMPT], proven: true },
    Agent { id: "opencode", command: &["opencode", "run", "--auto", PROMPT], proven: true },
    Agent { id: "gemini", command: &["gemini", "--approval-mode", "auto_edit", "-p", PROMPT], proven: true },
    agent("cursor", &["cursor-agent", "-p", "--force", PROMPT]),
    Agent { id: "copilot", command: &["copilot", "--allow-all-tools", "-p", PROMPT], proven: true },
    Agent { id: "pi", command: &["pi", "-p", PROMPT], proven: true },
    Agent { id: "cline", command: &["cline", "-y", PROMPT], proven: true },
    Agent { id: "goose", command: &["goose", "run", "-t", PROMPT], proven: true },
    agent("antigravity", &["agy", "-p", PROMPT]),
    Agent { id: "qwen", command: &["qwen", "--approval-mode", "auto-edit", "-p", PROMPT], proven: true },
    Agent { id: "crush", command: &["crush", "run", PROMPT], proven: true },
    Agent { id: "kilo", command: &["kilo", "run", "--auto", PROMPT], proven: true },
    Agent { id: "grok", command: &["grok", "--permission-mode", "auto", "-p", PROMPT], proven: true },
    agent("amp", &["amp", "-x", PROMPT]),
    Agent { id: "droid", command: &["droid", "exec", "--auto", "low", PROMPT], proven: true },
    agent("kiro", &["kiro-cli", "chat", "--no-interactive", "--trust-all-tools", PROMPT]),
    Agent { id: "codebuddy", command: &["codebuddy", "--permission-mode", "acceptEdits", "-p", PROMPT], proven: true },
    Agent { id: "kimi", command: &["kimi", "-p", PROMPT], proven: true },
    agent("devin", &["devin", "--permission-mode", "accept-edits", "-p", PROMPT]),
    Agent { id: "vibe", command: &["vibe", "--prompt", PROMPT], proven: true },
    Agent { id: "aider", command: &["aider", "--yes", "--no-auto-commits", "--message", PROMPT], proven: true },
    agent("auggie", &["auggie", "--print", PROMPT]),
    Agent { id: "letta", command: &["letta", "-p", PROMPT], proven: true },
    agent("qoder", &["qodercli", "--permission-mode", "accept_edits", "-p", PROMPT]),
    Agent { id: "forgecode", command: &["forge", "-p", PROMPT], proven: true },
    agent("rovodev", &["acli", "rovodev", "run", PROMPT]),
    Agent { id: "junie", command: &["junie", PROMPT], proven: true },
];

/// Commands that keep an agent from editing while it only plans. The others
/// run as usual: their copy is disposable. Gemini is one of them on purpose,
/// since leaving its plan mode without a terminal turns every approval off.
const PLANNING: &[(&str, &[&str])] = &[
    ("claude", &["claude", "-p", "--permission-mode", "plan", PROMPT]),
    ("codex", &["codex", "exec", "--sandbox", "read-only", PROMPT]),
    ("opencode", &["opencode", "run", "--agent", "plan", PROMPT]),
    ("cursor", &["cursor-agent", "-p", "--mode", "ask", PROMPT]),
    ("droid", &["droid", "exec", PROMPT]),
];

/// The program's full path, when it is installed.
pub fn installed(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|dir| dir.join(program)).find(|file| file.is_file())
}

/// One agent to run: a known id with an optional model (`claude:haiku`), or a
/// command of your own (`name=command --flag {prompt}`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Runner {
    pub name: String,
    pub command: Vec<String>,
}

/// The agents in `claude,own=run --tags a,b {prompt},codex`. A command of your
/// own may hold commas, so it ends only behind its prompt and before another agent.
pub fn specs(list: &[String]) -> Vec<String> {
    let begins = |rest: &str| {
        let rest = rest.trim_start();
        let after = rest.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || "-_.:/#".contains(c));
        let id = rest.split([',', ':']).next().unwrap_or_default().trim();
        (after.len() < rest.len() && after.starts_with('=')) || AGENTS.iter().any(|agent| agent.id == id)
    };
    let mut out = Vec::new();
    for text in list {
        let mut from = 0;
        for (at, _) in text.match_indices(',') {
            let own = &text[from..at];
            if own.contains('=') && !(own.contains(PROMPT) && begins(&text[at + 1..])) {
                continue;
            }
            out.push(own.trim().to_owned());
            from = at + 1;
        }
        out.push(text[from..].trim().to_owned());
    }
    out.retain(|spec| !spec.is_empty());
    out
}

impl Runner {
    /// With `plan`, the agent is started read-only where it has such a mode.
    pub fn parse(spec: &str, plan: bool) -> anyhow::Result<Self> {
        if let Some((name, command)) = spec.split_once('=') {
            let (mut commands, _) = agent_sessions::shell::parse(command);
            anyhow::ensure!(commands.len() == 1, "the command for {name} must be one program and its arguments; put anything longer in a script");
            let command = commands.remove(0).words;
            anyhow::ensure!(command.iter().any(|word| word == PROMPT), "the command for {name} needs a {PROMPT} word");
            return Ok(Self { name: name.to_owned(), command });
        }
        let (id, model) = spec.split_once(':').map_or((spec, None), |(id, model)| (id, Some(model)));
        let known = AGENTS.iter().find(|agent| agent.id == id);
        let Some(agent) = known else { anyhow::bail!("unknown agent {id}; see `unsaid agents`, or give name=command with {PROMPT}") };
        let planning = PLANNING.iter().find(|(id, _)| plan && *id == agent.id).map(|(_, command)| *command);
        let mut command: Vec<String> = planning.unwrap_or(agent.command).iter().map(|word| (*word).to_owned()).collect();
        if let Some(model) = model {
            // Subcommands come first and every agent here takes --model before the prompt.
            let at = command.iter().rposition(|word| word == PROMPT).unwrap_or(command.len());
            let at = if command[at - 1].starts_with('-') && command[at - 1] != "--auto" { at - 1 } else { at };
            command.splice(at..at, ["--model".to_owned(), model.to_owned()]);
        }
        Ok(Self { name: spec.to_owned(), command })
    }

    pub fn args(&self, prompt: &str) -> Vec<String> {
        self.command[1..].iter().map(|word| if word == PROMPT { prompt.to_owned() } else { word.clone() }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_go_before_the_prompt_and_its_flag() {
        let words = |spec: &str| Runner::parse(spec, false).unwrap().command.join(" ");
        assert_eq!(words("claude:haiku"), "claude -p --permission-mode acceptEdits --model haiku {prompt}");
        assert_eq!(words("opencode:a/b"), "opencode run --auto --model a/b {prompt}");
        assert_eq!(words("gemini:x"), "gemini --approval-mode auto_edit --model x -p {prompt}");
        let planning = |spec: &str| Runner::parse(spec, true).unwrap().command.join(" ");
        assert_eq!(planning("claude:haiku"), "claude -p --permission-mode plan --model haiku {prompt}");
        assert_eq!(planning("opencode:a/b"), "opencode run --agent plan --model a/b {prompt}");
        assert_eq!(planning("gemini"), Runner::parse("gemini", false).unwrap().command.join(" "));
    }

    #[test]
    fn a_comma_in_an_own_command_does_not_end_it() {
        let read = |list: &str| specs(&[list.to_owned()]);
        assert_eq!(read("claude,opencode:a/b"), ["claude", "opencode:a/b"]);
        assert_eq!(read("claude,nobody"), ["claude", "nobody"]);
        assert_eq!(read("a=run --tools Read,Edit,Write {prompt},b=run {prompt} --tags x,y,codex"), ["a=run --tools Read,Edit,Write {prompt}", "b=run {prompt} --tags x,y", "codex"]);
        assert_eq!(read("m:a/b=echo {prompt},m:a_b=echo {prompt}"), ["m:a/b=echo {prompt}", "m:a_b=echo {prompt}"]);
        assert_eq!(Runner::parse("a=sh -c 'echo hi > hi.txt' {prompt}", false).unwrap().command, ["sh", "-c", "echo hi > hi.txt", "{prompt}"]);
        assert!(Runner::parse("a=echo {prompt} | cat", false).is_err());
    }

    #[test]
    fn own_commands_need_a_prompt() {
        assert_eq!(Runner::parse("mine=./run.sh {prompt}", false).unwrap().args("a b"), ["a b"]);
        assert!(Runner::parse("mine=./run.sh", false).is_err());
        assert!(Runner::parse("nobody", false).is_err());
    }

    #[test]
    fn every_agent_takes_a_prompt() {
        assert!(AGENTS.iter().all(|agent| agent.command.contains(&PROMPT)));
        assert!(PLANNING.iter().all(|(id, command)| command.contains(&PROMPT) && AGENTS.iter().any(|agent| agent.id == *id)));
    }
}

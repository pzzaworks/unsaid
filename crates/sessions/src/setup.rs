//! Registers a tool with the hooks of the agents on this machine, so that it
//! runs at the right moment without anyone asking for it.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde_json::{Map, Value, json};

/// When a hook runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    /// A session begins.
    Start,
    /// The user has sent a message.
    Prompt,
    /// A tool call has finished.
    After,
    /// A tool call has failed, where the agent tells the two apart.
    Failed,
    /// The agent is about to finish.
    Stop,
    /// A subagent begins.
    Helper,
    /// A subagent is about to finish.
    HelperStop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// `{ "hooks": { "<event>": [{ "hooks": [{ "type", "command" }] }] } }`
    Grouped,
    /// The same groups without the `hooks` around them.
    Bare,
    /// `{ "version": 1, "hooks": { "<event>": [{ "command" }] } }`
    Flat,
    /// A file of our own in a folder the agent reads whole.
    Own,
    /// A JavaScript plugin of our own.
    Plugin,
}

/// An agent whose hooks can answer it.
#[derive(Debug)]
pub struct Host {
    pub id: &'static str,
    programs: &'static [&'static str],
    /// The variable that moves the agent's folder, and that folder in the home.
    folder: (&'static str, &'static str),
    /// The file inside it. `{tool}` stands for our name.
    file: &'static str,
    layout: Layout,
    /// Event names for start, prompt, after, failed and stop.
    events: [Option<&'static str>; 5],
    /// Event names for a subagent's start and stop, where the agent has them.
    helpers: [Option<&'static str>; 2],
    /// Its own logs cannot be read, so the hook has to keep them.
    pub recorded: bool,
    /// What the user still has to do.
    pub note: Option<&'static str>,
}

const CLAUDE: [Option<&str>; 5] = [Some("SessionStart"), Some("UserPromptSubmit"), Some("PostToolUse"), Some("PostToolUseFailure"), Some("Stop")];
/// The same names, from agents without an event for a failed call.
const CLAUDE_LESS: [Option<&str>; 5] = [Some("SessionStart"), Some("UserPromptSubmit"), Some("PostToolUse"), None, Some("Stop")];

const fn host(id: &'static str, programs: &'static [&'static str], folder: (&'static str, &'static str), file: &'static str, layout: Layout, events: [Option<&'static str>; 5]) -> Host {
    Host { id, programs, folder, file, layout, events, helpers: [None, None], recorded: false, note: None }
}

pub const HOSTS: &[Host] = &[
    Host {
        helpers: [Some("SubagentStart"), Some("SubagentStop")],
        ..host("claude", &["claude"], ("CLAUDE_CONFIG_DIR", ".claude"), "settings.json", Layout::Grouped, CLAUDE)
    },
    Host {
        note: Some("run /hooks in Codex once and trust them"),
        ..host("codex", &["codex"], ("CODEX_HOME", ".codex"), "hooks.json", Layout::Grouped, CLAUDE_LESS)
    },
    Host {
        note: Some("restart OpenCode"),
        ..host("opencode", &["opencode"], ("OPENCODE_CONFIG_DIR", ".config/opencode"), "plugins/{tool}.js", Layout::Plugin, CLAUDE)
    },
    host("gemini", &["gemini"], ("", ".gemini"), "settings.json", Layout::Grouped, [Some("SessionStart"), Some("BeforeAgent"), Some("AfterTool"), None, Some("AfterAgent")]),
    host("qwen", &["qwen"], ("", ".qwen"), "settings.json", Layout::Grouped, CLAUDE),
    host("droid", &["droid"], ("", ".factory"), "hooks.json", Layout::Bare, CLAUDE_LESS),
    host("codebuddy", &["codebuddy"], ("", ".codebuddy"), "settings.json", Layout::Grouped, CLAUDE_LESS),
    Host {
        recorded: true,
        ..host(
            "cursor",
            &["cursor", "cursor-agent"],
            ("", ".cursor"),
            "hooks.json",
            Layout::Flat,
            [Some("sessionStart"), Some("beforeSubmitPrompt"), Some("postToolUse"), Some("postToolUseFailure"), Some("stop")],
        )
    },
    Host {
        recorded: true,
        ..host(
            "copilot",
            &["copilot"],
            ("COPILOT_HOME", ".copilot"),
            "hooks/{tool}.json",
            Layout::Own,
            [Some("sessionStart"), Some("userPromptSubmitted"), Some("postToolUse"), Some("postToolUseFailure"), Some("agentStop")],
        )
    },
];

pub fn host_of(id: &str) -> Option<&'static Host> {
    HOSTS.iter().find(|host| host.id == id)
}

impl Host {
    pub fn installed(&self) -> bool {
        let path = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&path).any(|dir| self.programs.iter().any(|program| dir.join(program).is_file()))
    }

    pub fn file(&self, tool: &str, home: &Path) -> PathBuf {
        let (variable, folder) = self.folder;
        let folder = std::env::var_os(variable).filter(|value| !variable.is_empty() && !value.is_empty()).map_or_else(|| home.join(folder), PathBuf::from);
        folder.join(self.file.replace("{tool}", tool))
    }

    fn event(&self, moment: Moment) -> Option<&'static str> {
        self.events.iter().chain(&self.helpers).nth(moment as usize).copied().flatten()
    }
}

/// What a tool wants run, and when: `(Moment::After, "nudge --agent claude")`.
pub type Wish<'a> = (Moment, &'a str);

/// Writes the wishes into the agent's settings, in place of any earlier ones.
/// With no wishes it only takes ours out. Returns the file when it changed.
pub fn apply(host: &Host, tool: &str, program: &Path, wishes: &[Wish], home: &Path) -> anyhow::Result<Option<PathBuf>> {
    let file = host.file(tool, home);
    let old = match std::fs::read_to_string(&file) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", file.display())),
    };
    if matches!(host.layout, Layout::Own | Layout::Plugin) {
        if old.as_deref().is_some_and(|text| !text.contains(&mark(tool))) {
            bail!("{} was not written by {tool}; it stays as it is", file.display());
        }
        if wishes.is_empty() {
            return Ok(if old.is_some() { std::fs::remove_file(&file).map(|()| Some(file))? } else { None });
        }
    }
    let new = match host.layout {
        Layout::Plugin => plugin(host, tool, program, wishes),
        Layout::Own => pretty(&json!({ "version": 1, "description": mark(tool), "hooks": own(host, program, wishes) }))?,
        Layout::Grouped | Layout::Bare | Layout::Flat => {
            if old.is_none() && wishes.is_empty() {
                return Ok(None);
            }
            let mut settings: Value = match old.as_deref().map(str::trim) {
                None | Some("") => json!({}),
                Some(text) => serde_json::from_str(text).with_context(|| format!("{} is not plain JSON; it stays as it is", file.display()))?,
            };
            if !merge(&mut settings, host, tool, program, wishes).with_context(|| format!("in {}", file.display()))? {
                return Ok(None);
            }
            pretty(&settings)?
        }
    };
    if old.as_deref() == Some(new.as_str()) {
        return Ok(None);
    }
    replace(&file, &new)?;
    Ok(Some(file))
}

/// Homebrew keeps every version in a folder of its own and removes the old
/// ones. The link in its `bin` stays, so hooks name that.
fn lasting(tool: &str, program: PathBuf) -> PathBuf {
    let prefix = program.ancestors().find(|dir| dir.ends_with(Path::new("Cellar").join(tool))).and_then(|dir| dir.ancestors().nth(2));
    prefix.map(|prefix| prefix.join("bin").join(tool)).filter(|link| link.exists()).unwrap_or(program)
}

/// The `init` command: sets the tool up for every agent found here, or for the
/// ones named, and says what it did. Removing looks at every agent.
pub fn init(tool: &str, only: &[String], remove: bool, wishes: impl Fn(&Host) -> Vec<(Moment, String)>) -> anyhow::Result<()> {
    if let Some(unknown) = only.iter().find(|id| host_of(id).is_none()) {
        let known: Vec<&str> = HOSTS.iter().map(|host| host.id).collect();
        bail!("{unknown} has no hooks {tool} can answer through; it knows {}", known.join(", "));
    }
    let home = PathBuf::from(std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).context("no home folder")?);
    let program = lasting(tool, std::env::current_exe()?);
    let chosen = |host: &&Host| if only.is_empty() { remove || host.installed() } else { only.iter().any(|id| id == host.id) };
    let (mut found, mut failed) = (0, 0);
    for host in HOSTS.iter().filter(chosen) {
        let wishes = if remove { Vec::new() } else { wishes(host) };
        let wishes: Vec<Wish> = wishes.iter().map(|(moment, args)| (*moment, args.as_str())).collect();
        found += 1;
        match apply(host, tool, &program, &wishes, &home) {
            Ok(Some(file)) if remove => println!("{:<10} removed from {}", host.id, file.display()),
            Ok(Some(file)) => {
                println!("{:<10} {}", host.id, file.display());
                host.note.iter().for_each(|note| println!("{:<10} {note}", ""));
            }
            Ok(None) if remove => found -= 1,
            Ok(None) => println!("{:<10} already set up", host.id),
            Err(error) => {
                failed += 1;
                println!("{:<10} left alone: {error:#}", host.id);
            }
        }
    }
    if found == 0 {
        println!("{}", if remove { "Nothing to remove." } else { "No agent with hooks was found. Name one with --agent." });
    }
    if failed > 0 {
        bail!("{failed} could not be set up");
    }
    Ok(())
}

fn mark(tool: &str) -> String {
    format!("Written by {tool} init. Remove it with {tool} init --remove.")
}

fn pretty(value: &Value) -> anyhow::Result<String> {
    Ok(format!("{}\n", serde_json::to_string_pretty(value)?))
}

/// The settings are whole at every moment: an agent may read them right now.
fn replace(file: &Path, text: &str) -> anyhow::Result<()> {
    // Many people keep their settings elsewhere and link to them.
    let file = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
    let folder = file.parent().context("the settings have no folder")?;
    std::fs::create_dir_all(folder)?;
    let draft = folder.join(format!(".{}.{}", file.file_name().unwrap_or_default().to_string_lossy(), std::process::id()));
    std::fs::write(&draft, text)?;
    if let Ok(about) = std::fs::metadata(&file) {
        std::fs::set_permissions(&draft, about.permissions())?;
    }
    std::fs::rename(&draft, &file).with_context(|| format!("cannot write {}", file.display()))
}

fn command(program: &Path, args: &str) -> String {
    let program = program.to_string_lossy();
    let plain = program.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '-' | '_' | ':' | '\\'));
    if plain { format!("{program} {args}") } else { format!("\"{program}\" {args}") }
}

/// Whether a command runs `tool`, wherever it was installed when it was added.
fn runs(command: &str, tool: &str) -> bool {
    let program = match command.strip_prefix('"') {
        Some(rest) => rest.split('"').next(),
        None => command.split_whitespace().next(),
    };
    let name = program.unwrap_or_default().rsplit(['/', '\\']).next().unwrap_or_default();
    name.strip_suffix(".exe").unwrap_or(name) == tool
}

fn own(host: &Host, program: &Path, wishes: &[Wish]) -> Value {
    let mut hooks = Map::new();
    for (moment, args) in wishes {
        let Some(event) = host.event(*moment) else { continue };
        let list = hooks.entry(event).or_insert_with(|| json!([]));
        list.as_array_mut().expect("made as a list above").push(json!({ "type": "command", "command": command(program, args) }));
    }
    Value::Object(hooks)
}

/// Puts our entries into the settings. Returns whether anything changed.
fn merge(settings: &mut Value, host: &Host, tool: &str, program: &Path, wishes: &[Wish]) -> anyhow::Result<bool> {
    let before = settings.clone();
    let settings = settings.as_object_mut().context("the settings are not an object")?;
    if host.layout == Layout::Flat && !wishes.is_empty() {
        settings.entry("version").or_insert(json!(1));
    }
    let bare = host.layout == Layout::Bare;
    let hooks = if bare { &mut *settings } else { settings.entry("hooks").or_insert_with(|| json!({})).as_object_mut().context("`hooks` is not an object")? };
    let ours = |hook: &Value| hook["command"].as_str().is_some_and(|command| runs(command, tool));
    hooks.retain(|_, groups| {
        let Some(groups) = groups.as_array_mut() else { return true };
        let count = groups.len();
        groups.retain_mut(|group| {
            if ours(group) {
                return false;
            }
            let Some(list) = group.get_mut("hooks").and_then(Value::as_array_mut) else { return true };
            let count = list.len();
            list.retain(|hook| !ours(hook));
            !list.is_empty() || count == 0
        });
        // A list the user left empty means something; one we emptied does not.
        !groups.is_empty() || count == 0
    });
    for (moment, args) in wishes {
        let Some(event) = host.event(*moment) else { continue };
        let run = command(program, args);
        let entry = if host.layout == Layout::Flat { json!({ "command": run }) } else { json!({ "hooks": [{ "type": "command", "command": run }] }) };
        hooks.entry(event).or_insert_with(|| json!([])).as_array_mut().with_context(|| format!("`{event}` is not a list"))?.push(entry);
    }
    let empty = hooks.is_empty();
    if !bare && empty && before["hooks"] != json!({}) {
        settings.shift_remove("hooks");
    }
    Ok(before != Value::Object(settings.clone()))
}

/// OpenCode has no command hooks, so a small plugin passes its calls on.
fn plugin(host: &Host, tool: &str, program: &Path, wishes: &[Wish]) -> String {
    let args = |moment: Moment| wishes.iter().find(|(at, _)| *at == moment).map(|(_, args)| args.split_whitespace().collect::<Vec<_>>());
    let list = json!({ "SessionStart": args(Moment::Start), "UserPromptSubmit": args(Moment::Prompt), "PostToolUse": args(Moment::After), "PostToolUseFailure": args(Moment::Failed) });
    PLUGIN
        .replace("__MARK__", &mark(tool))
        .replace("__ID__", &json!(format!("{tool}-{}", host.id)).to_string())
        .replace("__PROGRAM__", &json!(program.to_string_lossy()).to_string())
        .replace("__ARGS__", &list.to_string())
}

const PLUGIN: &str = r#"// __MARK__
import { spawn } from "node:child_process";

const PROGRAM = __PROGRAM__;
const ARGS = __ARGS__;

/** Runs our program on one event. Whatever goes wrong, the agent goes on. */
const ask = (event, payload) =>
  new Promise((resolve) => {
    if (!ARGS[event]) return resolve("");
    const child = spawn(PROGRAM, ARGS[event], { stdio: ["pipe", "pipe", "ignore"], timeout: 20000 });
    let said = "";
    child.stdout.on("data", (part) => (said += part));
    child.on("error", () => resolve(""));
    child.on("close", () => resolve(said.trim()));
    child.stdin.on("error", () => {});
    child.stdin.end(JSON.stringify({ hook_event_name: event, ...payload }));
  });

const textOf = (result) => {
  const { content, output } = result ?? {};
  if (typeof content === "string") return content;
  if (content?.length) return content.map((part) => part.text ?? "").join("\n");
  return typeof output === "string" ? output : JSON.stringify(output ?? "");
};

export default {
  id: __ID__,
  async setup(ctx) {
    const cwd = ctx.location.directory;
    const started = new Map();
    const answers = new Map();
    await ctx.session.hook("context", async (event) => {
      const id = event.sessionID ?? "";
      if (!started.has(id)) started.set(id, ask("SessionStart", { session_id: id, cwd }));
      const text = await started.get(id);
      if (text && !event.system.some((part) => part.text === text)) event.system.push({ type: "text", text });
      if (!ARGS.UserPromptSubmit) return;
      // The model sees every message again at every step, so an answer stays with its request.
      const heard = [text];
      for (const message of event.messages) {
        if (message.role !== "user" || !Array.isArray(message.content)) continue;
        const prompt = textOf(message);
        const key = `${id} ${message.id ?? prompt}`;
        if (!answers.has(key)) answers.set(key, ask("UserPromptSubmit", { session_id: id, cwd, prompt, heard: JSON.stringify(heard) }));
        const said = await answers.get(key);
        if (said && !message.content.some((part) => part.text === said)) message.content.push({ type: "text", text: said });
        heard.push(prompt, said);
      }
    });
    await ctx.tool.hook("execute.after", async (event) => {
      const failed = event.status === "error";
      const before = failed ? (event.error?.message ?? textOf(event.result)) : textOf(event.result);
      const call = { session_id: event.sessionID, cwd, tool_name: event.tool, tool_input: event.input };
      const said = await ask(failed ? "PostToolUseFailure" : "PostToolUse", failed ? { ...call, error: before } : { ...call, tool_response: before });
      if (!said) return;
      if (failed && event.error) event.error = { ...event.error, message: `${before}\n\n${said}` };
      else event.result = { ...event.result, content: [{ type: "text", text: before }, { type: "text", text: said }] };
    });
  },
};
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hooks_name_the_link_that_survives_an_upgrade() {
        let prefix = tempfile::tempdir().unwrap();
        let program = prefix.path().join("Cellar/x/0.1.0/bin/x");
        assert_eq!(lasting("x", program.clone()), program, "no link, no change");
        std::fs::create_dir(prefix.path().join("bin")).unwrap();
        std::fs::write(prefix.path().join("bin/x"), "").unwrap();
        assert_eq!(lasting("x", program), prefix.path().join("bin/x"));
        assert_eq!(lasting("x", "/usr/bin/x".into()), Path::new("/usr/bin/x"));
    }

    const WISHES: &[Wish] = &[(Moment::After, "nudge --agent x"), (Moment::Failed, "nudge --agent x"), (Moment::Stop, "gate")];

    fn put(host: &Host, home: &Path, wishes: &[Wish]) -> Option<PathBuf> {
        apply(host, "tool", Path::new("/opt/bin/tool"), wishes, home).unwrap()
    }

    #[test]
    fn keeps_what_the_user_had_and_leaves_no_trace() {
        let home = tempfile::tempdir().unwrap();
        let before = "{\n  \"model\": \"x\",\n  \"hooks\": {\n    \"Stop\": [\n      {\n        \"hooks\": [\n          {\n            \"type\": \"command\",\n            \"command\": \"mine.sh\"\n          }\n        ]\n      }\n    ],\n    \"PreCompact\": []\n  },\n  \"a\": 1\n}\n";
        for id in ["claude", "codex", "qwen", "gemini", "codebuddy"] {
            let host = host_of(id).unwrap();
            let file = host.file("tool", home.path());
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, before).unwrap();
            assert_eq!(put(host, home.path(), WISHES).as_ref(), Some(&file));
            let once = std::fs::read_to_string(&file).unwrap();
            assert!(once.contains("mine.sh") && once.contains("/opt/bin/tool nudge --agent x"), "{once}");
            assert_eq!(put(host, home.path(), WISHES), None, "a second run changes nothing");
            assert_eq!(put(host, home.path(), &[]), Some(file.clone()));
            assert_eq!(std::fs::read_to_string(&file).unwrap(), before, "{id}");
        }
    }

    #[test]
    fn each_agent_gets_its_own_shape() {
        let home = tempfile::tempdir().unwrap();
        let read = |id: &str| -> Value { serde_json::from_str(&std::fs::read_to_string(put(host_of(id).unwrap(), home.path(), WISHES).unwrap()).unwrap()).unwrap() };
        assert_eq!(read("claude")["hooks"]["PostToolUseFailure"][0]["hooks"][0]["command"], "/opt/bin/tool nudge --agent x");
        assert_eq!(read("droid")["Stop"][0]["hooks"][0]["command"], "/opt/bin/tool gate");
        assert_eq!(read("cursor"), json!({ "version": 1, "hooks": {
            "postToolUse": [{ "command": "/opt/bin/tool nudge --agent x" }],
            "postToolUseFailure": [{ "command": "/opt/bin/tool nudge --agent x" }],
            "stop": [{ "command": "/opt/bin/tool gate" }],
        } }));
        assert_eq!(read("copilot")["hooks"]["agentStop"][0]["command"], "/opt/bin/tool gate");
        assert!(read("codex")["hooks"].get("PostToolUseFailure").is_none());
    }

    #[test]
    fn subagents_are_heard_only_where_the_agent_has_an_event_for_them() {
        let events = |id: &str| [Moment::Stop, Moment::Helper, Moment::HelperStop].map(|moment| host_of(id).unwrap().event(moment));
        assert_eq!(events("claude"), [Some("Stop"), Some("SubagentStart"), Some("SubagentStop")]);
        assert_eq!(events("qwen"), [Some("Stop"), None, None]);
        assert_eq!(events("cursor"), [Some("stop"), None, None]);
    }

    #[test]
    fn never_touches_a_file_it_cannot_read_or_did_not_write() {
        let home = tempfile::tempdir().unwrap();
        for (id, text) in [("claude", "{ // mine\n}"), ("opencode", "export default {}"), ("copilot", "{}")] {
            let host = host_of(id).unwrap();
            let file = host.file("tool", home.path());
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, text).unwrap();
            for wishes in [WISHES, &[]] {
                assert!(apply(host, "tool", Path::new("/opt/bin/tool"), wishes, home.path()).is_err());
                assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
            }
        }
    }

    #[test]
    fn finds_its_own_commands_after_a_move() {
        assert!(runs("/old/place/tool nudge", "tool") && runs("\"/a b/tool\" gate", "tool") && runs("tool gate", "tool"));
        assert!(!runs("/opt/tool/other nudge", "tool") && !runs("toolbox nudge", "tool"));
        assert_eq!(command(Path::new("/a b/tool"), "gate"), "\"/a b/tool\" gate");
    }

    #[cfg(unix)]
    #[test]
    fn follows_a_link_to_the_real_settings() {
        let home = tempfile::tempdir().unwrap();
        let real = home.path().join("dotfiles.json");
        std::fs::write(&real, "{}").unwrap();
        std::fs::create_dir(home.path().join(".claude")).unwrap();
        let link = home.path().join(".claude/settings.json");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        put(host_of("claude").unwrap(), home.path(), WISHES);
        assert!(link.is_symlink() && std::fs::read_to_string(&real).unwrap().contains("nudge"));
    }
}

//! Registers a tool with the hooks of the agents on this machine, so that it
//! runs at the right moment without anyone asking for it.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde_json::{Map, Value, json};

use crate::skill;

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

    /// Whether `init` has set `tool` up here.
    fn has(&self, tool: &str, home: &Path) -> bool {
        self.has_in(tool, &self.file(tool, home))
    }

    fn has_in(&self, tool: &str, file: &Path) -> bool {
        let Ok(text) = std::fs::read_to_string(file) else { return false };
        if matches!(self.layout, Layout::Own | Layout::Plugin) {
            return text.contains(&mark(tool));
        }
        let settings: Value = serde_json::from_str(&text).unwrap_or_default();
        let events = if self.layout == Layout::Bare { &settings } else { &settings["hooks"] };
        let groups = events.as_object().into_iter().flat_map(Map::values).filter_map(Value::as_array).flatten();
        groups.flat_map(|group| group["hooks"].as_array().into_iter().flatten().chain([group])).any(|hook| hook["command"].as_str().is_some_and(|command| runs(command, tool)))
    }

    /// Whether a variable says which folder is meant.
    fn is_moved(&self) -> bool {
        std::env::var_os(self.folder.0).is_some_and(|value| !value.is_empty())
    }

    /// Folders beside the usual one that the agent keeps for another account,
    /// such as `~/.claude-work`.
    fn others(&self, home: &Path) -> Vec<PathBuf> {
        // What the agent itself writes there. Other programs use such names too.
        let sign = match self.id {
            "claude" => ".claude.json",
            "codex" => "sessions",
            _ => return Vec::new(),
        };
        let begins = format!("{}-", self.folder.1);
        let beside = std::fs::read_dir(home).into_iter().flatten().filter_map(Result::ok).filter(|entry| entry.file_name().to_string_lossy().starts_with(&begins));
        let mut others: Vec<PathBuf> = beside.map(|entry| entry.path()).filter(|path| path.join(sign).exists()).collect();
        others.sort();
        others
    }

    /// Where this agent looks for skills.
    fn skills(&self, tool: &str, home: &Path) -> PathBuf {
        let [_, shared] = skill::folders(home);
        if self.id == "claude" { self.file(tool, home).with_file_name("skills") } else { shared }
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

/// Whether a plugin runs `tool` in an agent that `init` has set up as well.
/// The hooks of `init` answer then, so that nothing is told twice. A plugin
/// names its agent in a variable, which an older version of ours ignores.
pub fn is_second(tool: &str) -> bool {
    let agent = std::env::var(format!("{}_PLUGIN", tool.to_uppercase())).ok();
    agent.as_deref().and_then(host_of).zip(home()).is_some_and(|(host, home)| host.has(tool, &home))
}

fn home() -> Option<PathBuf> {
    ["HOME", "USERPROFILE"].iter().filter_map(std::env::var_os).find(|home| !home.is_empty()).map(PathBuf::from)
}

/// Homebrew keeps every version in a folder of its own and removes the old
/// ones. The link in its `bin` stays, so hooks name that.
fn lasting(tool: &str, program: PathBuf) -> PathBuf {
    let prefix = program.ancestors().find(|dir| dir.ends_with(Path::new("Cellar").join(tool))).and_then(|dir| dir.ancestors().nth(2));
    prefix.map(|prefix| prefix.join("bin").join(tool)).filter(|link| link.exists()).unwrap_or(program)
}

/// Where the skill goes, or is taken from: the places of the agents named, or
/// both. One that another agent here still uses is not taken away.
fn places(tool: &str, only: &[String], remove: bool, home: &Path) -> Vec<PathBuf> {
    let named = |host: &&Host| only.is_empty() || only.iter().any(|id| id == host.id);
    let mut places: Vec<PathBuf> = HOSTS.iter().filter(named).map(|host| host.skills(tool, home)).collect();
    places.dedup();
    if remove {
        places.retain(|place| !HOSTS.iter().any(|host| host.skills(tool, home) == *place && host.has(tool, home)));
    }
    places
}

/// The `init` command: sets the tool up for every agent found here, or for the
/// ones named, with its skill, and says what it did. Removing looks at every agent.
pub fn init(tool: &str, skill: &str, only: &[String], remove: bool, wishes: impl Fn(&Host) -> Vec<(Moment, String)>) -> anyhow::Result<()> {
    if let Some(unknown) = only.iter().find(|id| host_of(id).is_none()) {
        let known: Vec<&str> = HOSTS.iter().map(|host| host.id).collect();
        bail!("{unknown} has no hooks {tool} can answer through; it knows {}", known.join(", "));
    }
    let home = home().context("no home folder")?;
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
        // Another account may be for other work, so it is named and left to the user.
        let others = if host.is_moved() { Vec::new() } else { host.others(&home) };
        for other in others.iter().filter(|other| host.has_in(tool, &other.join(host.file)) == remove) {
            let (what, flag) = if remove { ("is set up too. To take it out", " --remove") } else { ("is a folder of its own. To set it up too", "") };
            println!("{:<10} {} {what}: {}=\"{}\" {tool} init --agent {}{flag}", "", other.display(), host.folder.0, other.display(), host.id);
        }
    }
    if found == 0 {
        println!("{}", if remove { "No hooks to remove." } else { "No agent with hooks was found. Name one with --agent." });
    }
    let places = places(tool, only, remove, &home);
    failed += if remove { skill::remove(tool, &places) } else { skill::install(tool, skill, &places) };
    if failed > 0 {
        bail!("{failed} could not be {}", if remove { "removed" } else { "set up" });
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
    let (id, program) = (json!(format!("{tool}-{}", host.id)), json!(program.to_string_lossy()));
    let code = PLUGIN.replace("export const plugin", "const plugin");
    format!("// {}\n{code}\nexport default plugin({{ id: {id}, args: {list}, env: {{}}, find: async () => {program} }});\n", mark(tool))
}

/// The npm packages hold the same file, for those who install us as a plugin.
const PLUGIN: &str = include_str!("opencode.mjs");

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

    #[test]
    fn names_the_folder_of_another_account_and_no_other_folder() {
        let home = tempfile::tempdir().unwrap();
        for (folder, file) in [(".claude-work", ".claude.json"), (".claude-mem", "settings.json"), (".claude", ".claude.json"), (".codex-two", "sessions")] {
            std::fs::create_dir(home.path().join(folder)).unwrap();
            std::fs::write(home.path().join(folder).join(file), "{}").unwrap();
        }
        let others = |id| host_of(id).unwrap().others(home.path());
        assert_eq!((others("claude"), others("codex"), others("gemini")), (vec![home.path().join(".claude-work")], vec![home.path().join(".codex-two")], vec![]));
    }

    #[test]
    fn the_skill_stays_while_another_agent_uses_it() {
        let home = tempfile::tempdir().unwrap();
        let [claude, shared] = skill::folders(home.path());
        let at = |only: &[&str], remove| places("tool", &only.iter().map(ToString::to_string).collect::<Vec<_>>(), remove, home.path());
        assert_eq!(at(&[], false), [claude.clone(), shared.clone()]);
        assert_eq!((at(&["claude"], false), at(&["codex", "cursor"], false)), (vec![claude.clone()], vec![shared.clone()]));
        put(host_of("codex").unwrap(), home.path(), WISHES).unwrap();
        assert_eq!((at(&["cursor"], true), at(&[], true)), (vec![], vec![claude]));
        put(host_of("codex").unwrap(), home.path(), &[]).unwrap();
        assert_eq!(at(&["cursor"], true), [shared]);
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
            assert!(host.has("tool", home.path()) && !host.has("other", home.path()));
            assert_eq!(put(host, home.path(), &[]), Some(file.clone()));
            assert_eq!(std::fs::read_to_string(&file).unwrap(), before, "{id}");
            assert!(!host.has("tool", home.path()));
        }
    }

    #[test]
    fn knows_where_it_is_set_up() {
        let home = tempfile::tempdir().unwrap();
        for host in HOSTS {
            assert!(!host.has("tool", home.path()), "{}", host.id);
            put(host, home.path(), WISHES);
            assert!(host.has("tool", home.path()), "{}", host.id);
        }
        let code = std::fs::read_to_string(host_of("opencode").unwrap().file("tool", home.path())).unwrap();
        assert!(code.starts_with("// Written by tool init.") && code.contains("\nconst plugin = ") && !code.contains("export const"), "{code}");
        assert!(code.ends_with(r#"env: {}, find: async () => "/opt/bin/tool" });
"#), "{code}");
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

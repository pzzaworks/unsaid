//! Holds the plugins to what `unsaid init` sets up.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

const TOOL: &str = env!("CARGO_PKG_NAME");

fn top() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(file: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(file).unwrap_or_else(|error| panic!("{}: {error}", file.display()))).unwrap()
}

/// Every event with what it runs, without the path of the program and the guard around it.
fn calls(hooks: &Value, agent: &str) -> Vec<(String, String)> {
    let guard = format!("if command -v {TOOL} >/dev/null; then {}_PLUGIN={agent} ", TOOL.to_uppercase());
    let groups = hooks["hooks"].as_object().unwrap().iter().flat_map(|(event, groups)| groups.as_array().unwrap().iter().map(move |group| (event, group)));
    let hooks = groups.flat_map(|(event, group)| group["hooks"].as_array().unwrap().iter().map(move |hook| (event, hook["command"].as_str().unwrap())));
    let mut out: Vec<(String, String)> = hooks
        .filter(|(_, command)| !command.contains("|| echo"))
        .map(|(event, command)| {
            let command = command.strip_prefix(&guard).map_or(command, |rest| rest.strip_suffix("; fi").unwrap());
            (event.clone(), command.split_once(&format!("{TOOL} ")).unwrap().1.to_owned())
        })
        .collect();
    out.sort();
    out
}

#[test]
fn the_plugin_runs_what_init_sets_up() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir(home.path().join("bin")).unwrap();
    for agent in ["claude", "codex", "opencode"] {
        std::fs::write(home.path().join("bin").join(agent), "").unwrap();
    }
    let done = Command::new(env!("CARGO_BIN_EXE_unsaid")).arg("init").env_clear().env("HOME", home.path()).env("PATH", home.path().join("bin")).output().unwrap();
    assert!(done.status.success(), "{done:?}");
    for (agent, made, shipped) in [("claude", ".claude", "claude-code"), ("codex", ".codex", "codex")] {
        let (plugin, settings) = (top().join("plugins").join(shipped), home.path().join(made).join(if agent == "claude" { "settings.json" } else { "hooks.json" }));
        assert_eq!(calls(&read(&plugin.join("hooks/hooks.json")), agent), calls(&read(&settings), agent), "{agent}");
        let skill = |folder: &Path| std::fs::read_to_string(folder.join("skills").join(TOOL).join("SKILL.md")).unwrap();
        let installed = skill(&home.path().join(if agent == "claude" { made } else { ".agents" }));
        assert_eq!(installed.split_once("\n\n<!-- Written by").unwrap().0, skill(&plugin).trim_end(), "{agent}");
    }
    // The file for OpenCode differs in its first line, and in how it finds the program.
    let code = |file: PathBuf| {
        let text = std::fs::read_to_string(file).unwrap();
        let (code, own) = text.split_once("export default plugin(").unwrap();
        // One reads `Event: ["a"],`, the other `"Event":["a"]` with `null` for the events it leaves out.
        let args = own.split_once("args: {").unwrap().1.split_once('}').unwrap().0;
        let args: String = args.chars().filter(|c| !c.is_whitespace() && *c != '"').collect();
        let events = ["SessionStart", "UserPromptSubmit", "PostToolUse", "PostToolUseFailure"];
        let args: Vec<Option<String>> = events.iter().map(|event| args.split_once(&format!("{event}:["))?.1.split_once(']').map(|(list, _)| list.to_owned())).collect();
        (code.split_once('\n').unwrap().1.trim().to_owned(), args)
    };
    let shipped = code(top().join("plugins/opencode").join(format!("{TOOL}.js")));
    assert!(shipped.1[0].is_some());
    assert_eq!(shipped, code(home.path().join(".config/opencode/plugins").join(format!("{TOOL}.js"))));
}

#[test]
fn every_manifest_names_this_version() {
    for file in ["plugins/claude-code/.claude-plugin/plugin.json", "plugins/codex/.codex-plugin/plugin.json"] {
        let manifest = read(&top().join(file));
        assert_eq!((&manifest["name"], &manifest["version"]), (&json!(TOOL), &json!(env!("CARGO_PKG_VERSION"))), "{file}");
    }
    assert_eq!(read(&top().join(".claude-plugin/marketplace.json"))["plugins"][0]["source"], "./plugins/claude-code");
    assert_eq!(read(&top().join(".agents/plugins/marketplace.json"))["plugins"][0]["source"]["path"], "./plugins/codex");
}

/// Runs the hook as the shell of an agent does, with the program on the path or without it.
fn hook(home: &Path, command: &str, path: &str) -> String {
    let mut child = Command::new("/bin/sh")
        .args(["-c", command])
        .env_clear()
        .env("HOME", home)
        .env("PATH", path)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let payload = json!({ "hook_event_name": "SessionStart", "source": "startup", "session_id": "a", "cwd": home });
    // Without the program nobody reads it.
    let _ = std::io::Write::write_all(&mut child.stdin.take().unwrap(), payload.to_string().as_bytes());
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn it_says_when_the_program_is_missing_and_leaves_the_work_to_init() {
    let home = tempfile::tempdir().unwrap();
    let hooks = read(&top().join("plugins/claude-code/hooks/hooks.json"));
    let commands: Vec<&str> = hooks["hooks"]["SessionStart"].as_array().unwrap().iter().map(|group| group["hooks"][0]["command"].as_str().unwrap()).collect();
    let bin = Path::new(env!("CARGO_BIN_EXE_unsaid")).parent().unwrap().to_str().unwrap();
    let said = |path: &str| commands.iter().map(|command| hook(home.path(), command, path)).collect::<String>();
    assert!(said("/usr/bin:/bin").starts_with("The Unsaid plugin is on, but the program it runs is not installed."));
    let with = format!("{bin}:/usr/bin:/bin");
    assert!(said(&with).contains("Noted:"), "{}", said(&with));
    std::fs::create_dir(home.path().join("agents")).unwrap();
    std::fs::write(home.path().join("agents/claude"), "").unwrap();
    let done = Command::new(env!("CARGO_BIN_EXE_unsaid")).arg("init").env_clear().env("HOME", home.path()).env("PATH", home.path().join("agents")).output().unwrap();
    assert!(done.status.success(), "{done:?}");
    assert_eq!(said(&with), "", "the hooks of init answer");
}

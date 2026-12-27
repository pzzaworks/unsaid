//! Runs the built program with small scripts in place of the agents.

use std::path::Path;
use std::process::Command;

use serde_json::Value;

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git").arg("-C").arg(repo).args(["-c", "user.name=t", "-c", "user.email=t@example.com"]).args(args).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn agents_that_choose_differently_are_told_apart() {
    let (repo, scripts) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(repo.path().join("package.json"), "{}").unwrap();
    git(repo.path(), &["init", "-q"]);
    git(repo.path(), &["add", "."]);
    git(repo.path(), &["commit", "-qm", "base"]);
    let agent = |name: &str, body: &str| {
        let file = scripts.path().join(name);
        std::fs::write(&file, body).unwrap();
        format!("{name}=sh {} {{prompt}}", file.display())
    };
    let agents = [
        agent("three", "echo 'const TRIES = 3;' > a.txt; echo 3 > limit"),
        agent("five", "echo 'const TRIES = 5;' > a.txt; echo 5 > limit"),
        agent("broken", "exit 1"),
    ];
    let output = unsaid(&["ask", "Limit the tries", "-n", "2", "--json", "--probe", "cat limit", "--agents", &agents.join(",")])
        .arg("--repo")
        .arg(repo.path())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "{said}");
    assert!(said.contains("broken#1 left out") && said.contains("broken#2 left out"), "{said}");
    let reading: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reading["attempts"].as_array().unwrap().len(), 4);
    let probe = reading["split"].as_array().unwrap().iter().find(|decision| decision["question"] == "cat limit").expect("the probe tells them apart");
    assert_eq!((&probe["nature"], &probe["observed"]), (&"habit".into(), &true.into()));
    assert_eq!(git(repo.path(), &["status", "--short"]), "", "the repository itself is left alone");
}

/// A repository with one commit, and a way to write scripts that act as agents.
fn setup() -> (tempfile::TempDir, tempfile::TempDir) {
    let (repo, scripts) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(repo.path().join("a.txt"), "a").unwrap();
    git(repo.path(), &["init", "-q"]);
    git(repo.path(), &["add", "."]);
    git(repo.path(), &["commit", "-qm", "base"]);
    (repo, scripts)
}

fn unsaid(args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_unsaid"));
    command.args(args).env_remove("UNSAID_RUN");
    command
}

#[test]
fn plans_are_read_from_what_agents_print() {
    let (repo, scripts) = setup();
    let agent = |name: &str, tries: u8| {
        let file = scripts.path().join(name);
        // Progress on stderr must not get between the lines of the answer.
        let body = format!("case \"$1\" in *'Limit the tries'*) ;; *) exit 1;; esac\necho 'Sure:'\necho '```json'\necho '{{\"decisions\": ['\necho thinking >&2\necho '{{\"topic\": \"limit\", \"key\": \"max attempts\", \"answer\": {tries}}}]}}'\necho '```'\n");
        std::fs::write(&file, body).unwrap();
        format!("{name}=sh {} {{prompt}}", file.display())
    };
    let agents = [agent("three", 3), agent("five", 5), "silent=echo nothing {prompt}".into()].join(",");
    let run = |format: &[&str]| {
        let output = unsaid(&["plan", "Limit the tries", "--agents", &agents]).args(format).arg("--repo").arg(repo.path()).output().unwrap();
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(output.status.success() && said.contains("silent left out: no list"), "{said}");
        String::from_utf8(output.stdout).unwrap()
    };
    let reading: Value = serde_json::from_str(&run(&["--json"])).unwrap();
    assert_eq!((&reading["split"][0]["question"], &reading["split"][0]["nature"]), (&"max attempts".into(), &"split".into()));
    assert!(run(&["--brief"]).contains("- max attempts: "));
    assert!(run(&[]).starts_with("2 plans part on 1 questions"));

    // One agent that cannot answer does not cost the other its plan.
    let agents = [agent("three", 3), "silent=false {prompt}".into()].join(",");
    let output = unsaid(&["plan", "Limit the tries", "--brief", "--agents", &agents]).arg("--repo").arg(repo.path()).output().unwrap();
    assert!(output.status.success() && String::from_utf8_lossy(&output.stderr).contains("only three answered, asking it again"));
    assert!(String::from_utf8_lossy(&output.stdout).contains("- max attempts: 3"));
}

#[test]
fn attempts_start_in_the_folder_you_are_in() {
    let (repo, _) = setup();
    std::fs::create_dir_all(repo.path().join("web/app")).unwrap();
    std::fs::write(repo.path().join("web/app/a.js"), "").unwrap();
    git(repo.path(), &["add", "."]);
    git(repo.path(), &["commit", "-qm", "web"]);
    git(repo.path(), &["remote", "add", "origin", "https://example.com/a.git"]);
    let agents = "a=sh -c 'echo \"const maxTries = 3;\" >> a.js' {prompt}";
    let ask = |folder: &Path| unsaid(&["ask", "x", "-n", "2", "--json", "--probe", "basename $PWD", "--probe", "no-such-program", "--agents", agents]).current_dir(folder).env("GIT_DIR", repo.path().join(".git")).output().unwrap();
    let output = ask(&repo.path().join("web/app"));
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{said}");
    assert!(said.contains("`no-such-program` fails in every result"), "{said}");
    let reading: Value = serde_json::from_slice(&output.stdout).unwrap();
    let assumed: Vec<(&str, &str)> = reading["assumed"].as_array().unwrap().iter().map(|item| (item["question"].as_str().unwrap(), item["answer"].as_str().unwrap())).collect();
    assert_eq!(assumed, [("basename $PWD", "app"), ("tests", "none"), ("max tries", "3")]);
    // With the variables of a git hook around it, the repository keeps its remote.
    assert_eq!(git(repo.path(), &["remote"]), "origin\n");

    let outside = tempfile::tempdir().unwrap();
    let output = unsaid(&["ask", "x", "-n", "2", "--agents", agents]).current_dir(outside.path()).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("not in a git repository"));
}

#[test]
fn stopping_it_stops_every_attempt() {
    let (repo, scripts) = setup();
    let agent = |name: &str| format!("{name}=sh -c 'sleep 60 & echo $! > {}; wait' {{prompt}}", scripts.path().join(name).display());
    let temporary = tempfile::tempdir().unwrap();
    let mut run = unsaid(&["ask", "x", "--agents", &[agent("one"), agent("two")].join(",")]).current_dir(repo.path()).env("TMPDIR", temporary.path()).stderr(std::process::Stdio::piped()).spawn().unwrap();
    let wait = |done: &dyn Fn() -> bool| (0..200).any(|_| done() || { std::thread::sleep(std::time::Duration::from_millis(50)); false });
    let pid = |name: &str| std::fs::read_to_string(scripts.path().join(name)).unwrap_or_default().trim().to_owned();
    assert!(wait(&|| !pid("one").is_empty() && !pid("two").is_empty()), "both have started");
    let signal = |kind: &str, pid: &str| Command::new("kill").args([kind, pid]).stderr(std::process::Stdio::null()).status().unwrap().success();
    assert!(signal("-INT", &run.id().to_string()));
    assert_eq!(run.wait().unwrap().code(), Some(130));
    assert!(wait(&|| !signal("-0", &pid("one")) && !signal("-0", &pid("two"))), "nothing goes on in the background");
    assert_eq!(std::fs::read_dir(temporary.path()).unwrap().count(), 0, "the copies are gone");
}

#[test]
fn an_attempt_cannot_start_another_run() {
    let (repo, scripts) = setup();
    let me = env!("CARGO_BIN_EXE_unsaid");
    let inner = "plan x --agents 'a=echo {prompt},b=echo {prompt}'";
    let log = scripts.path().join("log");
    let file = scripts.path().join("agent");
    // Once as a child, and once as a service that was not given the variable.
    std::fs::write(&file, format!("{me} {inner} 2>> {log}\nenv -u UNSAID_RUN {me} {inner} 2>> {log}\necho '{{\"decisions\": []}}'\n", log = log.display())).unwrap();
    let agents = format!("one=sh {} {{prompt}}", file.display());
    let output = unsaid(&["plan", "x", "-n", "2", "--jobs", "1", "--agents", &agents]).arg("--repo").arg(repo.path()).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let refused = std::fs::read_to_string(log).unwrap();
    assert_eq!(refused.matches("already inside an unsaid run").count(), 4, "{refused}");
}

#[test]
fn init_writes_to_home_or_to_the_project() {
    let (repo, home) = setup();
    // Only Claude Code is on this machine.
    let bin = tempfile::tempdir().unwrap();
    std::fs::write(bin.path().join("claude"), "").unwrap();
    let hooked = || std::fs::read_to_string(home.path().join(".claude/settings.json")).is_ok_and(|text| text.contains("gate") && text.contains("nudge --agent claude"));
    let run = |args: &[&str]| {
        let output = unsaid(args).env("HOME", home.path()).env_remove("CLAUDE_CONFIG_DIR").env_remove("CODEX_HOME").env("PATH", bin.path()).current_dir(repo.path()).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap()
    };
    let skills = |root: &Path| [".claude", ".agents"].iter().filter(|dir| root.join(dir).join("skills/unsaid/SKILL.md").exists()).count();
    assert_eq!(run(&["init"]).lines().filter(|line| line.starts_with("skill ")).count(), 2);
    assert_eq!((skills(home.path()), skills(repo.path())), (2, 0));
    assert!(hooked() && !home.path().join(".codex").exists());
    run(&["init", "--project"]);
    run(&["init", "--remove"]);
    assert_eq!((skills(home.path()), skills(repo.path())), (0, 2));
    assert!(!hooked());
}

#[test]
fn a_session_starts_with_what_the_project_settled() {
    let (repo, home) = setup();
    let start = |agent: &str| {
        let payload = serde_json::json!({ "hook_event_name": "SessionStart", "cwd": repo.path().join("src") }).to_string();
        std::fs::create_dir_all(repo.path().join("src")).unwrap();
        let mut child = unsaid(&["nudge", "--agent", agent]).env("HOME", home.path()).env_remove("XDG_DATA_HOME").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), payload.as_bytes()).unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
    };
    let ask = "When the user says something that later sessions have to know";
    assert!(start("opencode").starts_with(ask), "nothing is settled yet");
    let long = "do this ".repeat(20);
    std::fs::write(repo.path().join(".unsaid"), format!("# ours\nmax attempts = 5\npackage zod = no\nnote = {long}\n")).unwrap();
    let said: Value = serde_json::from_str(&start("claude")).unwrap();
    let said = said["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
    assert!(said.contains("- max attempts = 5\n- package zod = no") && !said.contains("do this"), "{said}");
    let said = start("opencode");
    assert!(said.starts_with("This project keeps") && said.contains(ask), "{said}");
}

#[test]
fn a_session_is_not_told_what_was_just_said_in_it() {
    let (repo, home) = setup();
    let root = repo.path().canonicalize().unwrap();
    let log = home.path().join(".claude/projects").join(root.to_string_lossy().replace(|c: char| !c.is_ascii_alphanumeric(), "-"));
    std::fs::create_dir_all(&log).unwrap();
    for (id, text) in [("one", "Always write amounts in cents."), ("two", "Never use a default export\nin this project.")] {
        let line = serde_json::json!({ "type": "user", "sessionId": id, "cwd": root, "timestamp": "2026-01-01T00:00:00Z", "message": { "role": "user", "content": text } });
        std::fs::write(log.join(format!("{id}.jsonl")), line.to_string()).unwrap();
    }
    let start = |heard: &[&str]| {
        let payload = serde_json::json!({ "hook_event_name": "SessionStart", "cwd": root, "heard": serde_json::to_string(heard).unwrap() }).to_string();
        let mut child = unsaid(&["nudge", "--agent", "opencode"]).env("HOME", home.path()).env_remove("XDG_DATA_HOME").env_remove("CLAUDE_CONFIG_DIR").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), payload.as_bytes()).unwrap();
        let said = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
        (said.contains("in cents"), said.contains("default export"))
    };
    assert_eq!(start(&[]), (true, true));
    assert_eq!(start(&["Never use a default export\nin this project."]), (true, false));
}

#[test]
fn a_finished_session_shows_what_the_agent_picked() {
    let (repo, home) = setup();
    let root = repo.path().canonicalize().unwrap();
    let code = "export const MAX_ATTEMPTS = 5;\nexport const LOCK_MS = 15 * 60_000;\n";
    std::fs::write(root.join("lockout.ts"), code).unwrap();
    let log = home.path().join(".claude/projects").join(root.to_string_lossy().replace(|c: char| !c.is_ascii_alphanumeric(), "-"));
    std::fs::create_dir_all(&log).unwrap();
    let line = |kind: &str, content: Value| serde_json::json!({ "type": kind, "sessionId": "abcdef123456", "cwd": root, "timestamp": "2026-01-01T00:00:00Z", "message": { "role": kind, "content": content } }).to_string();
    let write = serde_json::json!([{ "type": "tool_use", "id": "w", "name": "Write", "input": { "file_path": root.join("lockout.ts"), "content": code } }]);
    std::fs::write(log.join("abcdef123456.jsonl"), [line("user", "Lock an account for 15 minutes".into()), line("assistant", write)].join("\n")).unwrap();
    let run = |args: &[&str]| {
        let output = unsaid(args).arg("--repo").arg(&root).env("HOME", home.path()).env_remove("CLAUDE_CONFIG_DIR").env_remove("CODEX_HOME").output().unwrap();
        (output.status.success(), String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr))
    };
    let (_, said) = run(&["review"]);
    assert!(said.contains("1 from you") && said.contains("max attempts = 5") && said.contains("lockout.ts:1") && !said.contains("lock ms"), "{said}");
    let (_, page) = run(&["review", "--markdown"]);
    assert!(page.contains("| `max attempts = 5` | `lockout.ts:1` | not named by the agent |") && page.contains("No test was written.") && page.contains("From the log of session `abcdef123456`"), "{page}");
    assert!(run(&["settle", "max attempts = 3"]).0);
    let (passed, said) = run(&["review", "--check"]);
    assert!(!passed && said.contains("you decided 3"), "{said}");
    let gate = |extra: &str| {
        let payload = serde_json::json!({ "transcript_path": log.join("abcdef123456.jsonl"), "last_assistant_message": extra }).to_string();
        let mut child = unsaid(&["gate"]).env("HOME", home.path()).env_remove("CLAUDE_CONFIG_DIR").env_remove("CODEX_HOME").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), payload.as_bytes()).unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
    };
    assert!(gate("Done.").contains("the user decided 3"));
    std::fs::remove_file(root.join(".unsaid")).unwrap();
    assert!(gate("Done.").contains("max attempts = 5") && gate("It allows 5 attempts.").is_empty());
    assert!(run(&["settle", "MAX_ATTEMPTS=5"]).0);
    assert!(run(&["review", "--check"]).0);

    // A long list is cut, and says so.
    let many: String = (10..20).map(|at| format!("export const MAX_PART_{at} = {at};\n")).collect();
    std::fs::write(root.join("lockout.ts"), &many).unwrap();
    let write = serde_json::json!([{ "type": "tool_use", "id": "w", "name": "Write", "input": { "file_path": root.join("lockout.ts"), "content": many } }]);
    std::fs::write(log.join("abcdef123456.jsonl"), [line("user", "Split the parts".into()), line("assistant", write)].join("\n")).unwrap();
    let said = gate("Done.");
    assert!(said.matches("lockout.ts:").count() == 8 && said.contains(&format!("and 2 more; `unsaid review --repo '{}'` lists them all", root.display())), "{said}");

    // A page that leaves something out does not say that there was nothing.
    let small = "export const port = 8080;\n";
    std::fs::write(root.join("lockout.ts"), small).unwrap();
    let write = serde_json::json!([{ "type": "tool_use", "id": "w", "name": "Write", "input": { "file_path": root.join("lockout.ts"), "content": small } }]);
    std::fs::write(log.join("abcdef123456.jsonl"), [line("user", "Start the server".into()), line("assistant", write)].join("\n")).unwrap();
    let (_, page) = run(&["review", "--markdown"]);
    assert!(page.contains("1 smaller choice left out") && !page.contains("Nothing that was not asked for"), "{page}");
}

/// A file is only left out when a tool made it, new ones included, and never in silence.
#[test]
fn what_a_tool_made_is_left_out_by_name() {
    let (repo, _scripts) = setup();
    let check = || {
        let output = unsaid(&["review", "--check"]).arg("--repo").arg(repo.path()).env("HOME", repo.path()).output().unwrap();
        (output.status.code(), format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)))
    };
    std::fs::write(repo.path().join(".unsaid"), "max attempts = 3\n").unwrap();
    std::fs::write(repo.path().join("code.mjs"), "// The code is generated by the server and mailed to the user.\nexport const MAX_ATTEMPTS = 5;\n").unwrap();
    let (status, said) = check();
    assert_eq!(status, Some(1), "{said}");
    assert!(!said.contains("left out"), "{said}");

    // Not in git yet, and marked all the same.
    std::fs::write(repo.path().join(".gitattributes"), "code.mjs linguist-generated\n").unwrap();
    let (status, said) = check();
    assert_eq!(status, Some(0), "{said}");
    assert!(said.contains("a tool made them: code.mjs"), "{said}");

    std::fs::write(repo.path().join(".gitattributes"), "code.mjs linguist-generated=false\n").unwrap();
    std::fs::write(repo.path().join("code.mjs"), "// Code generated by hand. DO NOT EDIT.\nexport const MAX_ATTEMPTS = 5;\n").unwrap();
    assert_eq!(check().0, Some(1), ".gitattributes has the last word");
}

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
    let run = |args: &[&str]| {
        let output = unsaid(args).env("HOME", home.path()).current_dir(repo.path()).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap()
    };
    let skills = |root: &Path| [".claude", ".agents"].iter().filter(|dir| root.join(dir).join("skills/unsaid/SKILL.md").exists()).count();
    assert_eq!(run(&["init"]).matches("wrote").count(), 2);
    assert_eq!((skills(home.path()), skills(repo.path())), (2, 0));
    run(&["init", "--project"]);
    run(&["init", "--remove"]);
    assert_eq!((skills(home.path()), skills(repo.path())), (0, 2));
}

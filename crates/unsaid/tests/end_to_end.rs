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
    let output = Command::new(env!("CARGO_BIN_EXE_unsaid"))
        .args(["ask", "Limit the tries", "-n", "2", "--json", "--probe", "cat limit", "--agents", &agents.join(",")])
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

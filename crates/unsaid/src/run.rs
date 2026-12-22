//! Runs agents side by side, each in its own disposable copy.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};

use crate::agents::Runner;

/// Set for everything unsaid starts, so that an agent cannot start it again.
const INSIDE: &str = "UNSAID_RUN";
/// The same sign as a file above the copies, for agents whose work happens in
/// a background service that never sees the variable.
const SIGN: &str = ".unsaid-run";

/// Fails when this process was started by an attempt.
pub fn outside(repo: &Path) -> anyhow::Result<()> {
    let here = std::env::current_dir()?;
    let signed = [&here, repo].into_iter().flat_map(Path::ancestors).any(|dir| dir.join(SIGN).exists());
    if signed || std::env::var_os(INSIDE).is_some() {
        bail!("this is already inside an unsaid run; answer the prompt you were given instead");
    }
    Ok(())
}

/// One finished attempt at the task.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub name: String,
    /// The agent behind it; attempts by the same agent share it.
    pub agent: String,
    pub dir: PathBuf,
    pub base: PathBuf,
}

impl Candidate {
    /// What the agent printed as its answer, when the plan kept it apart.
    pub fn answer(&self) -> anyhow::Result<String> {
        Ok(String::from_utf8_lossy(&std::fs::read(self.dir.with_extension("out"))?).into_owned())
    }
}

fn git(dir: &Path, args: &[&str]) -> anyhow::Result<()> {
    let output = Command::new("git").arg("-C").arg(dir).args(args).output().context("git is needed")?;
    if !output.status.success() {
        bail!("git {}: {}", args.join(" "), String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(())
}

/// A clone of the repository's HEAD with no way back to it.
pub fn copy(repo: &Path, to: &Path) -> anyhow::Result<()> {
    let from = repo.to_string_lossy();
    let into = to.to_string_lossy();
    git(repo, &["clone", "--quiet", "--no-hardlinks", &from, &into])?;
    git(to, &["remote", "remove", "origin"])
}

/// Runs a command in its own process group and ends the whole group when the
/// time is up. Returns whether it finished well.
fn supervise(mut command: Command, limit: Duration) -> anyhow::Result<bool> {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.env(INSIDE, "1").stdin(Stdio::null()).spawn().with_context(|| format!("cannot start {:?}", command.get_program()))?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status.success());
        }
        if start.elapsed() > limit {
            let group = format!("-{}", child.id());
            Command::new("kill").args(["-KILL", "--", &group]).stderr(Stdio::null()).status()?;
            child.wait()?;
            bail!("stopped after {} seconds", limit.as_secs());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub struct Plan<'a> {
    pub repo: &'a Path,
    pub prompt: &'a str,
    pub runners: &'a [Runner],
    pub times: usize,
    pub jobs: usize,
    pub limit: Duration,
    pub work: &'a Path,
    /// Keep what an agent prints as its answer apart from its progress.
    pub apart: bool,
}

/// Every attempt that finished. Failed ones are reported and left out.
pub fn run(plan: &Plan) -> anyhow::Result<Vec<Candidate>> {
    let base = plan.work.join("base");
    copy(plan.repo, &base)?;
    let sign = plan.work.join(SIGN);
    File::create(&sign)?;
    let attempts: Vec<(usize, &Runner)> = (1..=plan.times).flat_map(|time| plan.runners.iter().map(move |runner| (time, runner))).collect();
    let next = AtomicUsize::new(0);
    let done = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..plan.jobs.clamp(1, attempts.len().max(1)) {
            scope.spawn(|| {
                while let Some((time, runner)) = attempts.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let name = if plan.times > 1 { format!("{}#{time}", runner.name) } else { runner.name.clone() };
                    let folder: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
                    let dir = plan.work.join(&folder);
                    let start = Instant::now();
                    match attempt(plan, runner, &dir, &plan.work.join(format!("{folder}.log"))) {
                        Ok(()) => {
                            eprintln!("  {name} finished in {}s", start.elapsed().as_secs());
                            let candidate = Candidate { name, agent: runner.name.clone(), dir, base: base.clone() };
                            done.lock().expect("no panics while held").push(candidate);
                        }
                        Err(error) => eprintln!("  {name} left out: {error:#}"),
                    }
                }
            });
        }
    });
    std::fs::remove_file(&sign)?;
    let mut done = done.into_inner().expect("no panics while held");
    done.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(done)
}

fn attempt(plan: &Plan, runner: &Runner, dir: &Path, log: &Path) -> anyhow::Result<()> {
    copy(plan.repo, dir)?;
    let progress = File::create(log)?;
    let answer = dir.with_extension("out");
    let output = if plan.apart { File::create(&answer)? } else { progress.try_clone()? };
    let mut command = Command::new(&runner.command[0]);
    command.args(runner.args(plan.prompt)).current_dir(dir).stdout(output).stderr(progress);
    if !supervise(command, plan.limit)? {
        let mut text = std::fs::read_to_string(log).unwrap_or_default();
        text.push_str(&std::fs::read_to_string(answer).unwrap_or_default());
        bail!("it failed: {}", text.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("no output"));
    }
    Ok(())
}

/// What a shell command prints in a candidate's folder, for comparison.
pub fn probe(script: &str, dir: &Path, limit: Duration) -> anyhow::Result<String> {
    let output = tempfile::NamedTempFile::new()?;
    let mut command = Command::new("sh");
    command.args(["-c", script]).current_dir(dir).stdout(output.reopen()?).stderr(Stdio::null());
    let well = supervise(command, limit)?;
    let text = std::fs::read(output.path())?;
    // The copy's own path would make every answer unique.
    let text = String::from_utf8_lossy(&text).replace(&*dir.to_string_lossy(), ".").trim().to_owned();
    Ok(match (well, text.is_empty()) {
        (true, true) => "(prints nothing)".into(),
        (true, false) => text,
        (false, true) => "(fails)".into(),
        (false, false) => format!("{text} (fails)"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "a").unwrap();
        for args in [&["init", "-q"][..], &["add", "."], &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-qm", "a"]] {
            git(dir.path(), args).unwrap();
        }
        dir
    }

    #[test]
    fn attempts_work_in_copies_and_failures_are_left_out() {
        let (repo, work) = (repo(), tempfile::tempdir().unwrap());
        let script = repo.path().join("fake.sh");
        std::fs::write(&script, "echo \"$1\" > out.txt").unwrap();
        let good = Runner { name: "good".into(), command: vec!["sh".into(), script.to_string_lossy().into(), "{prompt}".into()] };
        let bad = Runner { name: "bad".into(), command: vec!["false".into(), "{prompt}".into()] };
        let plan = Plan { repo: repo.path(), prompt: "hello there", runners: &[good, bad], times: 2, jobs: 4, limit: Duration::from_secs(20), work: work.path(), apart: false };
        let done = run(&plan).unwrap();
        assert_eq!(done.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["good#1", "good#2"]);
        assert_eq!(std::fs::read_to_string(done[0].dir.join("out.txt")).unwrap(), "hello there\n");
        assert!(!repo.path().join("out.txt").exists());
    }

    #[test]
    fn slow_commands_end_with_their_children() {
        let start = Instant::now();
        let error = probe("sleep 30 & sleep 30", Path::new("."), Duration::from_millis(300)).unwrap_err();
        assert!(error.to_string().contains("stopped"));
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}

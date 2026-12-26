//! Runs agents side by side, each in its own disposable copy.

use std::collections::BTreeSet;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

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
    /// Where in `dir` the work started, when that is not its top.
    pub folder: PathBuf,
}

impl Candidate {
    /// What the agent printed as its answer, when the plan kept it apart.
    pub fn answer(&self) -> anyhow::Result<String> {
        Ok(String::from_utf8_lossy(&std::fs::read(self.dir.with_extension("out"))?).into_owned())
    }
}

/// The variables that point git at one repository. A git hook sets them, and
/// with them every command here would work on that repository, not on a copy.
static POINTERS: LazyLock<Vec<String>> = LazyLock::new(|| {
    let output = Command::new("git").args(["rev-parse", "--local-env-vars"]).output();
    output.map(|output| String::from_utf8_lossy(&output.stdout).lines().map(str::to_owned).collect()).unwrap_or_default()
});

/// A command that finds its repository by its folder alone.
fn command(program: &str) -> Command {
    let mut command = Command::new(program);
    POINTERS.iter().for_each(|name| {
        command.env_remove(name);
    });
    command
}

fn git(dir: &Path, args: &[&str]) -> anyhow::Result<String> {
    let output = command("git").arg("-C").arg(dir).args(args).output().context("git is needed")?;
    if !output.status.success() {
        bail!("git {}: {}", args.join(" "), String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim_end().to_owned())
}

/// The top of the repository around `folder`, and the way back down to it.
pub fn top(folder: &Path) -> anyhow::Result<(PathBuf, PathBuf)> {
    let top = git(folder, &["rev-parse", "--show-toplevel"]).ok().and_then(|top| Path::new(&top).canonicalize().ok());
    let top = top.with_context(|| format!("{} is not in a git repository, and the copies are clones of one", folder.display()))?;
    git(&top, &["rev-parse", "--verify", "--quiet", "HEAD"]).ok().with_context(|| format!("{} has no commit yet, so there is nothing to copy", top.display()))?;
    let below = folder.strip_prefix(&top).unwrap_or(Path::new("")).to_owned();
    if !below.as_os_str().is_empty() && git(&top, &["cat-file", "-e", &format!("HEAD:{}", below.display())]).is_err() {
        bail!("{} is not in the last commit, which is what the copies hold", below.display());
    }
    Ok((top, below))
}

/// How many files differ from the last commit, and so are not in the copies.
pub fn uncommitted(repo: &Path) -> usize {
    git(repo, &["status", "--porcelain", "--untracked-files=all"]).map_or(0, |list| list.lines().count())
}

/// A clone of the repository's HEAD with no way back to it.
pub fn copy(repo: &Path, to: &Path) -> anyhow::Result<()> {
    let from = repo.to_string_lossy();
    let into = to.to_string_lossy();
    git(repo, &["clone", "--quiet", "--no-hardlinks", &from, &into])?;
    git(to, &["remote", "remove", "origin"])?;
    Ok(())
}

/// The process groups at work, so that none outlives this program.
static RUNNING: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());

fn running() -> MutexGuard<'static, BTreeSet<u32>> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Ends a process group, or what is left of it.
fn end(group: u32) {
    // Nothing left to end is the usual case, and no error.
    let _ = Command::new("kill").args(["-KILL", "--", &format!("-{group}")]).stderr(Stdio::null()).status();
}

/// Has Ctrl-C and a plain `kill` end every attempt and take the temporary
/// folder along. The attempts have groups of their own, so the terminal's
/// signal does not reach them.
pub fn end_with_me(temporary: &Path, work: &Path) -> anyhow::Result<()> {
    let (temporary, sign) = (temporary.to_owned(), work.join(SIGN));
    let mut signals = Signals::new([SIGINT, SIGTERM, SIGHUP]).context("cannot watch for Ctrl-C")?;
    std::thread::spawn(move || {
        if signals.forever().next().is_none() {
            return;
        }
        // Held until the end, so that no attempt starts in between.
        let running = running();
        running.iter().copied().for_each(end);
        // Best effort: there is nobody left to tell.
        let _ = std::fs::remove_file(&sign);
        let _ = std::fs::remove_dir_all(&temporary);
        eprintln!("stopped, and {} running attempts with it", running.len());
        std::process::exit(130);
    });
    Ok(())
}

/// Runs a command in its own process group and ends the whole group with it,
/// at the latest when the time is up. Returns whether it finished well.
fn supervise(mut command: Command, limit: Duration) -> anyhow::Result<bool> {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    command.env(INSIDE, "1").stdin(Stdio::null());
    let mut child = {
        let mut running = running();
        let child = command.spawn().with_context(|| format!("cannot start {:?}", command.get_program()))?;
        running.insert(child.id());
        child
    };
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(None) if start.elapsed() <= limit => std::thread::sleep(Duration::from_millis(100)),
            other => break other,
        }
    };
    // A server or a watcher it left behind would go on in the copy.
    end(child.id());
    let waited = child.wait();
    running().remove(&child.id());
    waited?;
    match status? {
        Some(status) => Ok(status.success()),
        None => bail!("stopped after {} seconds", limit.as_secs()),
    }
}

pub struct Plan<'a> {
    pub repo: &'a Path,
    /// Where in the repository the agents start.
    pub folder: &'a Path,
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
    // Names that differ only in signs or case would share a folder.
    let mut taken = BTreeSet::from(["base".to_owned(), "again".to_owned()]);
    let mut attempts = Vec::new();
    for (time, runner) in (1..=plan.times).flat_map(|time| plan.runners.iter().map(move |runner| (time, runner))) {
        let name = if plan.times > 1 { format!("{}#{time}", runner.name) } else { runner.name.clone() };
        let mut folder: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
        while !taken.insert(folder.to_lowercase()) {
            folder.push('_');
        }
        attempts.push((name, folder, runner));
    }
    let next = AtomicUsize::new(0);
    let done = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..plan.jobs.clamp(1, attempts.len().max(1)) {
            scope.spawn(|| {
                while let Some((name, folder, runner)) = attempts.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let dir = plan.work.join(folder);
                    let start = Instant::now();
                    match attempt(plan, runner, &dir, &plan.work.join(format!("{folder}.log"))) {
                        Ok(()) => {
                            eprintln!("  {name} finished in {}s", start.elapsed().as_secs());
                            let candidate = Candidate { name: name.clone(), agent: runner.name.clone(), dir, base: base.clone(), folder: plan.folder.to_owned() };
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
    let start = git(dir, &["rev-parse", "HEAD"])?;
    let mut command = command(&runner.command[0]);
    command.args(runner.args(plan.prompt)).current_dir(dir.join(plan.folder)).stdout(output).stderr(progress);
    let well = supervise(command, plan.limit)?;
    let said = || {
        let mut text = std::fs::read(log).unwrap_or_default();
        text.extend(std::fs::read(&answer).unwrap_or_default());
        last_line(&text).unwrap_or_else(|| "no output".into())
    };
    if !well {
        bail!("it failed: {}", said());
    }
    // An agent that asked something back, or was not allowed to write, says
    // nothing about the task. Its work may also be in commits of its own.
    if !plan.apart && uncommitted(dir) == 0 && git(dir, &["rev-parse", "HEAD"]).is_ok_and(|end| end == start) {
        bail!("it changed nothing: {}", said());
    }
    Ok(())
}

fn last_line(text: &[u8]) -> Option<String> {
    String::from_utf8_lossy(text).lines().rev().map(str::trim).find(|line| !line.is_empty()).map(str::to_owned)
}

/// What a shell command prints in a candidate's folder, for comparison. The
/// error is why there is nothing to compare.
pub fn probe(script: &str, candidate: &Candidate, limit: Duration) -> Result<String, String> {
    let run = || -> anyhow::Result<(bool, Vec<u8>, Vec<u8>)> {
        let (output, errors) = (tempfile::NamedTempFile::new()?, tempfile::NamedTempFile::new()?);
        let mut command = command("sh");
        command.args(["-c", script]).current_dir(candidate.dir.join(&candidate.folder)).stdout(output.reopen()?).stderr(errors.reopen()?);
        let well = supervise(command, limit)?;
        Ok((well, std::fs::read(output.path())?, std::fs::read(errors.path())?))
    };
    let (well, text, errors) = run().map_err(|error| format!("{error:#}"))?;
    // The copy's own path would make every answer unique.
    let text = String::from_utf8_lossy(&text).replace(&*candidate.dir.to_string_lossy(), ".").trim().to_owned();
    match (well, text.is_empty()) {
        (true, true) => Ok("(prints nothing)".into()),
        (true, false) => Ok(text),
        (false, true) => Err(last_line(&errors).unwrap_or_else(|| "it prints nothing".into())),
        (false, false) => Ok(format!("{text} (fails)")),
    }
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
        let plan = Plan { repo: repo.path(), prompt: "hello there", runners: &[good, bad], times: 2, jobs: 4, limit: Duration::from_secs(20), work: work.path(), apart: false, folder: Path::new("") };
        let done = run(&plan).unwrap();
        assert_eq!(done.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["good#1", "good#2"]);
        assert_eq!(std::fs::read_to_string(done[0].dir.join("out.txt")).unwrap(), "hello there\n");
        assert!(!repo.path().join("out.txt").exists());
    }

    #[test]
    fn names_that_look_alike_get_folders_of_their_own() {
        let (repo, work) = (repo(), tempfile::tempdir().unwrap());
        let own = |name: &str| Runner { name: name.into(), command: ["sh", "-c", "echo x > out.txt", "{prompt}"].map(Into::into).into() };
        let runners = ["m:a/b", "m:a_b", "M:A/B", "base"].map(own);
        let plan = Plan { repo: repo.path(), prompt: "x", runners: &runners, times: 1, jobs: 4, limit: Duration::from_secs(20), work: work.path(), apart: false, folder: Path::new("") };
        let done = run(&plan).unwrap();
        assert_eq!(done.iter().map(|item| &item.dir).collect::<BTreeSet<_>>().len(), 4);
    }

    #[test]
    fn an_attempt_that_changed_nothing_is_left_out() {
        let (repo, work) = (repo(), tempfile::tempdir().unwrap());
        let own = |name: &str, script: &str| Runner { name: name.into(), command: ["sh", "-c", script, "{prompt}"].map(Into::into).into() };
        let commits = "echo x > out.txt; git add .; git -c user.name=t -c user.email=t@example.com commit -qm x";
        let runners = [own("asks", "echo 'Which file do you mean?'"), own("works", "echo x > out.txt"), own("commits", commits)];
        let plan = Plan { repo: repo.path(), prompt: "x", runners: &runners, times: 1, jobs: 4, limit: Duration::from_secs(20), work: work.path(), apart: false, folder: Path::new("") };
        assert_eq!(run(&plan).unwrap().iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["commits", "works"]);
    }

    fn here() -> Candidate {
        Candidate { name: "a".into(), agent: "a".into(), dir: ".".into(), base: ".".into(), folder: PathBuf::new() }
    }

    #[test]
    fn slow_commands_end_with_their_children() {
        let start = Instant::now();
        let error = probe("sleep 30 & sleep 30", &here(), Duration::from_millis(300)).unwrap_err();
        assert!(error.contains("stopped"));
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn what_a_command_leaves_running_ends_with_it() {
        let left = probe("sleep 30 >/dev/null 2>&1 & echo $!", &here(), Duration::from_secs(20)).unwrap();
        // The signal is sent before `probe` returns; the process may take a moment.
        let gone = (0..50).any(|_| {
            std::thread::sleep(Duration::from_millis(20));
            !Command::new("kill").args(["-0", &left]).stderr(Stdio::null()).status().unwrap().success()
        });
        assert!(gone, "{left} is still running");
    }

    #[test]
    fn a_probe_that_only_fails_says_why() {
        assert!(probe("no-such-program", &here(), Duration::from_secs(20)).unwrap_err().contains("not found"));
        assert_eq!(probe("echo 3; exit 1", &here(), Duration::from_secs(20)).unwrap(), "3 (fails)");
    }

    #[test]
    fn copies_are_made_from_the_top_of_the_repository() {
        let repo = repo();
        std::fs::create_dir(repo.path().join("new")).unwrap();
        let root = repo.path().canonicalize().unwrap();
        assert_eq!(top(&root).unwrap(), (root.clone(), PathBuf::new()));
        assert!(top(&root.join("new")).unwrap_err().to_string().contains("not in the last commit"));
        assert!(top(tempfile::tempdir().unwrap().path()).unwrap_err().to_string().contains("not in a git repository"));
    }
}

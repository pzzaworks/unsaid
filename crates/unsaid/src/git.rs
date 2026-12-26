//! Asks git about a repository.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::LazyLock;

use anyhow::{Context, bail};

use crate::facts;

/// The variables that point git at one repository. A git hook sets them, and
/// with them every command here would work on that repository, not on a copy.
static POINTERS: LazyLock<Vec<String>> = LazyLock::new(|| {
    let output = Command::new("git").args(["rev-parse", "--local-env-vars"]).output();
    output.map(|output| String::from_utf8_lossy(&output.stdout).lines().map(str::to_owned).collect()).unwrap_or_default()
});

/// A command that finds its repository by its folder alone.
pub fn command(program: &str) -> Command {
    let mut command = Command::new(program);
    POINTERS.iter().for_each(|name| {
        command.env_remove(name);
    });
    command
}

fn checked(output: Output, args: &[&str]) -> anyhow::Result<Vec<u8>> {
    if !output.status.success() {
        bail!("git {}: {}", args.join(" "), String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(output.stdout)
}

pub fn git(dir: &Path, args: &[&str]) -> anyhow::Result<String> {
    let output = command("git").arg("-C").arg(dir).args(args).output().context("git is needed")?;
    Ok(String::from_utf8_lossy(&checked(output, args)?).trim_end().to_owned())
}

/// What a question to git answers, untouched. It takes no lock, so that it is
/// never in the way of what else happens in the repository.
fn ask(dir: &Path, args: &[&str], input: &str) -> anyhow::Result<Vec<u8>> {
    let mut command = command("git");
    command.arg("-C").arg(dir).args(args).env("GIT_OPTIONAL_LOCKS", "0").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().context("git is needed")?;
    let mut stdin = child.stdin.take();
    // Written from the side: git answers before it has read everything.
    let output = std::thread::scope(|scope| {
        scope.spawn(move || stdin.take().map(|mut stdin| stdin.write_all(input.as_bytes())));
        child.wait_with_output()
    })?;
    checked(output, args)
}

/// The parts of an answer to a question with `-z`.
fn parts(answer: &[u8]) -> Vec<String> {
    answer.split(|byte| *byte == 0).filter(|part| !part.is_empty()).map(|part| String::from_utf8_lossy(part).into_owned()).collect()
}

/// The top of the repository around a folder.
pub fn top(folder: &Path) -> Option<PathBuf> {
    git(folder, &["rev-parse", "--show-toplevel"]).ok().and_then(|top| Path::new(&top).canonicalize().ok())
}

/// How many files differ from the last commit.
pub fn uncommitted(repo: &Path) -> usize {
    git(repo, &["status", "--porcelain", "--untracked-files=all"]).map_or(0, |list| list.lines().count())
}

/// Every file of the repository, new ones too. What it ignores is not its own.
pub fn files(root: &Path) -> anyhow::Result<Vec<String>> {
    Ok(parts(&ask(root, &["ls-files", "-z", "--cached", "--others", "--exclude-standard"], "")?))
}

/// The commit a name stands for, or the point where HEAD left it, and when
/// that was, in seconds.
pub fn since(root: &Path, name: &str) -> anyhow::Result<(String, i64)> {
    let commit = git(root, &["rev-parse", "--verify", "--quiet", "--end-of-options", &format!("{name}^{{commit}}")]).ok();
    let commit = commit.with_context(|| format!("there is no commit `{name}` in {}", root.display()))?;
    let base = git(root, &["merge-base", &commit, "HEAD"]).ok();
    let base = base.with_context(|| format!("`{name}` and HEAD have no commit in common here; in a shallow clone, fetch more of the history"))?;
    let at = git(root, &["show", "-s", "--format=%ct", &base])?.parse()?;
    Ok((base, at))
}

/// How many commits came after `base`. A merge brings nothing of its own.
pub fn commits(root: &Path, base: &str) -> anyhow::Result<usize> {
    Ok(git(root, &["rev-list", "--count", "--no-merges", &format!("{base}..HEAD")])?.parse()?)
}

/// What `.gitattributes` says about files, the way GitHub reads it: whether a
/// tool made them or they were taken from elsewhere. New files are in it, too.
pub fn marked(root: &Path) -> anyhow::Result<HashMap<String, bool>> {
    let files = ask(root, &["ls-files", "-z", "--cached", "--others", "--exclude-standard"], "")?;
    let answer = ask(root, &["check-attr", "-z", "--stdin", "linguist-generated", "linguist-vendored"], &String::from_utf8_lossy(&files))?;
    let mut out = HashMap::new();
    let mut answer = parts(&answer).into_iter();
    while let (Some(path), Some(_), Some(value)) = (answer.next(), answer.next(), answer.next()) {
        let says = match value.as_str() {
            "set" | "true" => true,
            "unset" | "false" => false,
            _ => continue,
        };
        // One of the two marks is enough.
        *out.entry(path).or_insert(says) |= says;
    }
    Ok(out)
}

/// The files that are no longer what they were in `base`, committed or not,
/// each with the id of its earlier content, if it had one.
pub fn changed(root: &Path, base: &str) -> anyhow::Result<Vec<(String, Option<String>)>> {
    let answer = ask(root, &["diff", "--raw", "-z", "--no-renames", "--no-abbrev", "--ignore-submodules", base, "--"], "")?;
    let mut out = Vec::new();
    // `:100644 100644 <old id> <new id> M`, and the path as a part of its own.
    let mut answer = parts(&answer).into_iter();
    while let (Some(state), Some(path)) = (answer.next(), answer.next()) {
        let old = state.split(' ').nth(2).filter(|id| id.bytes().any(|byte| byte != b'0'));
        out.push((path, old.map(str::to_owned)));
    }
    out.extend(parts(&ask(root, &["ls-files", "-z", "--others", "--exclude-standard"], "")?).into_iter().map(|path| (path, None)));
    Ok(out)
}

/// The files of a commit, each with the id of its content.
pub fn tree(root: &Path, commit: &str) -> anyhow::Result<Vec<(String, String)>> {
    let row = |part: String| {
        let (state, path) = part.split_once('\t')?;
        Some((path.to_owned(), state.split(' ').nth(2)?.to_owned()))
    };
    Ok(parts(&ask(root, &["ls-tree", "-r", "-z", commit], "")?).into_iter().filter_map(row).collect())
}

/// The text behind each id. What is no text is left out.
pub fn texts<'a>(root: &Path, ids: impl Iterator<Item = &'a str>) -> anyhow::Result<HashMap<String, String>> {
    let wanted: String = ids.map(|id| format!("{id}\n")).collect();
    let answer = ask(root, &["cat-file", "--batch"], &wanted)?;
    let mut out = HashMap::new();
    let mut rest = &answer[..];
    // `<id> blob <size>`, a line break, the content, a line break.
    while let Some(end) = rest.iter().position(|byte| *byte == b'\n') {
        let head = String::from_utf8_lossy(&rest[..end]).into_owned();
        rest = &rest[end + 1..];
        let mut words = head.split(' ');
        let (Some(id), Some(_), Some(size)) = (words.next(), words.next(), words.next().and_then(|size| size.parse::<usize>().ok())) else { continue };
        if let Some(text) = facts::text(rest[..size].to_vec()) {
            out.insert(id.to_owned(), text);
        }
        rest = &rest[size + 1..];
    }
    Ok(out)
}

/// The commits made after a moment, in seconds.
pub fn after(root: &Path, at: i64) -> Vec<String> {
    let age = format!("--max-age={}", at + 1);
    git(root, &["rev-list", &age, "HEAD", "--"]).map_or_else(|_| Vec::new(), |list| list.lines().map(str::to_owned).collect())
}

/// The lines each of these commits added, with the file they went to. A line
/// that only moved, or got a comma, is not added. A merge adds what neither
/// side had, so mostly nothing.
pub fn additions(root: &Path, commits: &[String]) -> anyhow::Result<Vec<Vec<(String, String)>>> {
    let args = ["show", "--stdin", "--format=%x00", "--unified=0", "--no-renames", "--no-color", "--no-show-signature", "--no-ext-diff", "--no-textconv", "--src-prefix=a/", "--dst-prefix=b/"];
    let answer = ask(root, &args, &commits.iter().map(|commit| format!("{commit}\n")).collect::<String>())?;
    let read = |patch: &str| {
        let bare = |line: &str| line.trim().trim_end_matches(',').to_owned();
        let mut file = String::new();
        let mut out: Vec<(String, String)> = Vec::new();
        let mut gone: HashMap<String, usize> = HashMap::new();
        for line in patch.lines() {
            if let Some(path) = line.strip_prefix("+++ ") {
                file = path.strip_prefix("b/").unwrap_or_default().to_owned();
            } else if let Some(text) = line.strip_prefix('+') {
                out.push((file.clone(), text.to_owned()));
            } else if let Some(text) = line.strip_prefix('-').filter(|_| !line.starts_with("--- ")) {
                *gone.entry(bare(text)).or_default() += 1;
            }
        }
        out.retain(|(_, text)| gone.get_mut(&bare(text)).filter(|times| **times > 0).map(|times| *times -= 1).is_none());
        out
    };
    Ok(String::from_utf8_lossy(&answer).split('\0').skip(1).map(read).collect())
}

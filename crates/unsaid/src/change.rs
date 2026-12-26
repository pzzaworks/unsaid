//! What git says happened: since a session ended, and since a commit.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use agent_sessions::parse;
use anyhow::bail;

use crate::facts::{self, Pick};
use crate::git;
use crate::packages::{self, is_manifest};
use crate::review::{self, Covers, Kind, Project, Since, Trace};

/// The day of a moment where you are, and its seconds. SQLite is here for the
/// logs of some agents, and knows both the time zone and every way to write a time.
fn moment(at: &str) -> Option<(String, i64)> {
    let db = parse::open_db(Path::new(":memory:")).ok()?;
    db.query_row("SELECT date(?1, 'localtime'), CAST(strftime('%s', ?1) AS INTEGER)", [at], |row| Ok((row.get(0)?, row.get(1)?))).ok()
}

/// Whether a commit holds little more than the session's own work. One that
/// only takes lines away leaves nothing new to look at.
fn own(trace: &Trace, added: &[(String, String)]) -> bool {
    let says = |file: &str, line: &str| {
        let line = line.trim();
        // The frame around a list of packages is written by the tool.
        let frame = packages::is_list(file) && (line.ends_with('{') || line.starts_with('['));
        line.contains(char::is_alphanumeric) && !frame
    };
    let lines = added.iter().filter(|(file, line)| !facts::is_lockfile(file) && says(file, line));
    let (own, all) = lines.fold((0, 0), |(own, all), (file, line)| {
        let known = trace.wrote(line) || (packages::is_list(file) && trace.installed(line));
        (own + usize::from(known), all + 1)
    });
    all == 0 || own * 2 > all
}

/// How far the answer of a session that ended at `at` reaches. `None` when no
/// work came after it.
pub fn covers(project: &Project, at: Option<&str>, trace: &Trace) -> Option<Covers> {
    let (day, at) = moment(at?)?;
    let top = project.top();
    let after = git::after(&top, at);
    if after.is_empty() {
        return None;
    }
    let own = git::additions(&top, &after).map_or(0, |commits| commits.iter().filter(|added| own(trace, added)).count());
    (after.len() > own).then(|| Covers { day, later_commits: after.len() - own })
}

/// The changed code since a commit.
pub struct Change {
    pub since: Since,
    /// When that was, the way a log writes it.
    pub at: String,
    /// What the change decided: file, kind, value and line.
    pub fresh: Vec<(String, Kind, Pick, usize)>,
    /// Whether it brought a test.
    pub tested: bool,
}

/// A file before and after.
struct Turn {
    file: String,
    old: String,
    new: String,
}

/// Reads everything that changed since `commit`: what was committed, what was
/// not yet, and new files.
pub fn since(project: &Project, commit: &str) -> anyhow::Result<Change> {
    let top = project.top();
    if git::top(&top).is_none() {
        bail!("{} is not in a git repository, so nothing says what changed since `{commit}`", project.root().display());
    }
    let (base, at) = git::since(&top, commit)?;
    let changed: Vec<(String, Option<String>)> = git::changed(&top, &base)?;
    let (tests, rest): (Vec<_>, Vec<_>) = changed.into_iter().partition(|(path, _)| facts::is_test(path));
    let code: Vec<(String, Option<String>)> = rest.into_iter().filter(|(path, _)| facts::is_code(path) || is_manifest(path)).collect();
    let olds = git::texts(&top, code.iter().filter_map(|(_, old)| old.as_deref()))?;
    let now = |file: &str| if facts::is_source(&top, file) { facts::read(&top.join(file)).unwrap_or_default() } else { String::new() };
    let mut turns: Vec<Turn> = code.into_iter().map(|(file, old)| Turn { new: now(&file), old: old.and_then(|id| olds.get(&id).cloned()).unwrap_or_default(), file }).collect();
    turns.retain(|turn| !project.made(&turn.file, if turn.new.is_empty() { &turn.old } else { &turn.new }));
    let tested = tests.iter().any(|(path, _)| top.join(path).is_file()) || turns.iter().any(|turn| facts::tests(&turn.new) > facts::tests(&turn.old));
    let mut fresh = fresh(&turns);
    if fresh.iter().any(|(_, kind, ..)| *kind == Kind::Package) {
        let had = known_packages(&top, &base)?;
        fresh.retain(|(_, kind, pick, _)| *kind != Kind::Package || !had.contains(&pick.question));
    }
    let fresh = fresh.into_iter().filter_map(|(file, kind, pick, line)| Some((project.below(&file)?, kind, pick, line))).collect();
    let since = Since { commit: commit.to_owned(), commits: git::commits(&top, &base)?, uncommitted: git::uncommitted(&top), sessions: Vec::new() };
    Ok(Change { since, at: parse::iso(at), fresh, tested })
}

/// The packages any manifest had in `commit`, under the name of their question.
fn known_packages(top: &Path, commit: &str) -> anyhow::Result<BTreeSet<String>> {
    let manifests: Vec<(String, String)> = git::tree(top, commit)?.into_iter().filter(|(path, _)| is_manifest(path)).collect();
    let texts = git::texts(top, manifests.iter().map(|(_, id)| id.as_str()))?;
    let listed = |(path, id): &(String, String)| texts.get(id).map(|text| packages::packages(path, text)).unwrap_or_default();
    Ok(manifests.iter().flat_map(listed).map(|(name, _)| format!("package {name}")).collect())
}

/// A decision and where it stands in the file: its line, and a few lines
/// around it without their indent, to know it again elsewhere.
struct Spot {
    line: usize,
    text: String,
}

fn spots(file: &str, code: &str) -> BTreeMap<(Kind, Pick), Vec<Spot>> {
    let lines: Vec<&str> = code.lines().map(str::trim).collect();
    let mut out: BTreeMap<(Kind, Pick), Vec<Spot>> = BTreeMap::new();
    for (kind, pick, line) in review::decisions(file, code) {
        // A value has a name of its own. One hidden error looks like another,
        // so what it hides tells them apart.
        let from = if kind == Kind::Failure { line.saturating_sub(3) } else { line - 1 };
        let text = lines.get(from..line).unwrap_or_default().concat();
        out.entry((kind, pick)).or_default().push(Spot { line, text });
    }
    out
}

/// As many places of `a` as it has more than `b`, first those that `b` does
/// not know. A decision whose surroundings changed is no new one.
fn surplus(a: Vec<Spot>, b: &[Spot]) -> Vec<Spot> {
    let more = a.len().saturating_sub(b.len());
    let mut texts: Vec<&str> = b.iter().map(|spot| spot.text.as_str()).collect();
    let (mut other, mut same) = (Vec::new(), Vec::new());
    for spot in a {
        match texts.iter().position(|text| *text == spot.text) {
            Some(at) => {
                texts.swap_remove(at);
                same.push(spot);
            }
            None => other.push(spot),
        }
    }
    other.into_iter().chain(same).take(more).collect()
}

/// What the files decide now and did not before. Code that only moved, within
/// a file or to another one, decides nothing anew.
fn fresh(turns: &[Turn]) -> Vec<(String, Kind, Pick, usize)> {
    let mut come: Vec<(&str, Kind, Pick, Spot)> = Vec::new();
    let mut gone: Vec<(Kind, Pick, String)> = Vec::new();
    for turn in turns {
        let (mut old, new) = (spots(&turn.file, &turn.old), spots(&turn.file, &turn.new));
        for ((kind, pick), now) in new {
            let before = old.remove(&(kind, pick.clone())).unwrap_or_default();
            if before.len() > now.len() {
                gone.extend(surplus(before, &now).into_iter().map(|spot| (kind, pick.clone(), spot.text)));
            } else {
                come.extend(surplus(now, &before).into_iter().map(|spot| (turn.file.as_str(), kind, pick.clone(), spot)));
            }
        }
        gone.extend(old.into_iter().flat_map(|((kind, pick), spots)| spots.into_iter().map(move |spot| (kind, pick.clone(), spot.text))));
    }
    come.retain(|(_, kind, pick, spot)| {
        let moved = gone.iter().position(|(other, own, text)| (other, own) == (kind, pick) && (*kind != Kind::Failure || *text == spot.text));
        moved.map(|at| gone.swap_remove(at)).is_none()
    });
    come.into_iter().map(|(file, kind, pick, spot)| (file.to_owned(), kind, pick, spot.line)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(file: &str, old: &str, new: &str) -> Turn {
        Turn { file: file.into(), old: old.into(), new: new.into() }
    }

    fn found(turns: &[Turn]) -> Vec<String> {
        fresh(turns).into_iter().map(|(file, _, pick, line)| format!("{} {} {file}:{line}", pick.question, pick.answer)).collect()
    }

    #[test]
    fn a_value_that_only_moved_is_not_new() {
        let old = "const maxRetries = 3;\nconst lockMs = 500;\n";
        assert_eq!(found(&[turn("a.ts", old, "if (x) {\n    const lockMs = 500;\n    const maxRetries = 3;\n}\n")]), [""; 0]);
        assert_eq!(found(&[turn("a.ts", old, "const lockMs = 500;\n"), turn("b.ts", "", "export const maxRetries = 3;\n")]), [""; 0]);
        assert_eq!(found(&[turn("a.ts", old, "const maxRetries = 4;\nconst lockMs = 500;\n")]), ["max retries 4 a.ts:1"]);
        // It stands there twice now, and the second one is the new one.
        assert_eq!(found(&[turn("a.ts", old, "const maxRetries = 3;\nconst lockMs = 500;\nf({ maxRetries: 3 });\n")]), ["max retries 3 a.ts:3"]);
    }

    #[test]
    fn a_hidden_error_is_known_again_by_what_it_hides() {
        let hides = |call: &str| format!("try {{\n  {call};\n}} catch {{}}\n");
        assert_eq!(found(&[turn("a.ts", &hides("a()"), &format!("  {}", hides("a()").replace('\n', "\n  ")))]), [""; 0]);
        assert_eq!(found(&[turn("a.ts", &hides("a()"), &hides("a(1)"))]), [""; 0], "the same place in the code");
        assert_eq!(found(&[turn("a.ts", &hides("a()"), ""), turn("b.ts", "", &hides("a()"))]), [""; 0]);
        assert_eq!(found(&[turn("a.ts", &hides("a()"), ""), turn("b.ts", "", &hides("b()"))]), ["on error ignored b.ts:3"]);
    }

    #[test]
    fn a_moment_has_a_day() {
        assert_eq!(moment("2026-02-01T10:00:00.500Z").map(|(_, seconds)| seconds), Some(1_769_940_000));
        assert_eq!(moment("2026-02-01T12:00:00+02:00").map(|(_, seconds)| seconds), Some(1_769_940_000));
        assert!(moment("no time").is_none());
    }
}

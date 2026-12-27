//! The decisions you already made: the file they are kept in, and how the code
//! as it stands is held to them.

use std::cell::LazyCell;
use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path, PathBuf};

use anyhow::Context;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use regex::Regex;
use serde::Serialize;

use crate::amount::{self, Answer};
use crate::comments::{comments, within};
use crate::facts::{self, Pick};
use crate::packages;
use crate::review::{self, Choice, Kind, Project};

/// The file in a repository that holds the decisions you already made.
const FILE: &str = ".unsaid";

/// What a line of the file can be held to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Subject {
    /// A number under a name.
    Value,
    /// Whether a package may be there.
    Package,
    /// Whether a file or folder may be there.
    File,
    /// What happens to an error.
    Failure,
    /// Only a reader can tell, so it is told to the agents and not checked.
    Told,
}

/// One line of the file.
#[derive(Debug, Clone)]
pub struct Rule {
    /// The whole left side, as it is kept: `max retries in src/`.
    pub question: String,
    pub answer: String,
    /// What the answer lets a number be.
    amount: Option<Answer>,
    /// What someone wrote behind it, after a `#`.
    note: Option<String>,
    subject: Subject,
    /// What it is about: `max retries`, `zod` or `.github/workflows`.
    name: String,
    /// The files it is about, where the line names some.
    place: Option<Gitignore>,
    /// What the line has where a place could stand, though it is none here.
    nowhere: Option<String>,
}

/// Whether an answer turns something down. "No more than 5" does not.
fn refuses(answer: &str) -> bool {
    match first_word(answer).as_str() {
        "none" | "off" | "unlimited" => true,
        "no" | "never" => Answer::read(answer).is_none(),
        _ => false,
    }
}

fn allows(answer: &str) -> bool {
    matches!(first_word(answer).as_str(), "yes" | "added" | "ok" | "allowed")
}

fn first_word(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric()).next().unwrap_or_default().to_lowercase()
}

/// Whether a path of a line names something in the repository.
fn exists(repo: &Path, path: &str) -> bool {
    let inside = !path.is_empty() && Path::new(path).components().all(|part| matches!(part, Component::Normal(_)));
    inside && repo.join(path).exists()
}

/// A path as `.gitignore` would read it, with how it is written there, or
/// `None` when it is no path. A folder that is there needs no slash.
fn place(path: &str, repo: &Path) -> Option<(Gitignore, String)> {
    let path = path.strip_prefix("./").unwrap_or(path);
    let real = exists(repo, path);
    // So that the line still names a place when the folder is gone.
    let shown = if real && !path.contains(['/', '.']) { format!("{path}/") } else { path.to_owned() };
    let pattern = match path {
        "." | "" => "**".to_owned(),
        // The brackets of `app/[id]/` are a part of its name.
        _ if real => shown.chars().flat_map(|c| "[]*?!#\\".contains(c).then_some('\\').into_iter().chain([c])).collect(),
        _ if !path.contains(['/', '.']) || path.contains(char::is_whitespace) => return None,
        _ => path.to_owned(),
    };
    let mut builder = GitignoreBuilder::new("");
    builder.add_line(None, &pattern).ok()?;
    let place = builder.build().ok().filter(|place| !place.is_empty())?;
    Some((place, if shown.is_empty() { "./".to_owned() } else { shown }))
}

fn holds(place: &Gitignore, file: &str) -> bool {
    place.matched_path_or_any_parents(file, false).is_ignore()
}

impl Rule {
    /// A rule in the words of the one who gave it: `- money is always whole cents`.
    pub fn spoken(text: &str) -> Self {
        let text = text.trim().to_owned();
        Self { name: text.clone(), question: text, answer: String::new(), amount: None, note: None, subject: Subject::Told, place: None, nowhere: None }
    }

    /// Reads `maxAttempts = 5`, a line about the code in `repo`. The names of
    /// files and packages stay as they are written.
    pub fn read(line: &str, repo: &Path) -> Option<Self> {
        if let Some(text) = line.trim_start().strip_prefix("- ") {
            return (!text.trim().is_empty()).then(|| Self::spoken(text));
        }
        let (question, answer) = line.split_once('=')?;
        // `max wait <= 5` is an answer as well.
        let (question, room) = match question.trim_end() {
            question if question.ends_with('<') => (question.trim_end_matches('<'), "at most "),
            question if question.ends_with('>') => (question.trim_end_matches('>'), "at least "),
            question => (question, ""),
        };
        let (answer, note) = answer.split_once(" # ").map_or((answer, None), |(answer, note)| (answer, Some(note.trim().to_owned())));
        let (question, answer) = (question.trim(), facts::number(answer.trim_start_matches('=').trim()));
        if facts::question(question).is_empty() || answer.is_empty() {
            return None;
        }
        let answer = format!("{room}{answer}");
        let (kind, rest) = question.split_once(' ').map_or(("", question), |(kind, rest)| (kind, rest.trim()));
        let told = refuses(&answer) || allows(&answer);
        // `file upload = no` may well be about uploads.
        if kind == "file" && told && rest.contains(['/', '.']) && let Some((place, path)) = place(rest, repo) {
            return Some(Self { question: format!("file {path}"), answer, amount: None, note, subject: Subject::File, name: path, place: Some(place), nowhere: None });
        }
        // `limit in src/api.ts` is about that file alone.
        let within = |text: &str| text.rsplit_once(" in ").and_then(|(name, path)| Some((name.trim().to_owned(), place(path.trim(), repo)?)));
        let (name, path, place) = within(question).map_or_else(|| (question.to_owned(), None, None), |(name, (place, path))| (name, Some(path), Some(place)));
        let package = name.strip_prefix("package ").map(str::trim).filter(|name| told && !name.contains(' '));
        let plain = facts::question(&name);
        let refused = refuses(&answer);
        let amount = Answer::read(&answer).filter(|_| !refused);
        let (subject, name, shown) = if let Some(package) = package {
            (Subject::Package, package.to_owned(), format!("package {package}"))
        } else if plain == "on error" {
            (Subject::Failure, plain.clone(), plain)
        } else if amount.is_some() || (refused && review::rule(&plain)) {
            (Subject::Value, plain.clone(), plain)
        } else {
            (Subject::Told, plain.clone(), plain)
        };
        let nowhere = question.rsplit_once(" in ").filter(|_| path.is_none() && subject == Subject::Value).map(|(name, rest)| (facts::question(name), rest.trim().to_owned()));
        let question = match (&path, &nowhere) {
            (Some(path), _) => format!("{shown} in {path}"),
            // Kept as it is written: the folder may come later.
            (None, Some((name, rest))) => format!("{name} in {rest}"),
            (None, None) => shown,
        };
        Some(Self { question, answer, amount, note, subject, name, place, nowhere: nowhere.map(|(_, rest)| rest) })
    }

    /// One word means many things in one project, so without a place such a
    /// name is held only to what a session wrote. A unit is no second word.
    fn vague(&self) -> bool {
        self.subject == Subject::Value && self.place.is_none() && !amount::unit(&self.name).0.contains(' ')
    }

    /// What a check cannot do with this line, in words.
    pub fn limits(&self) -> Option<String> {
        if self.subject == Subject::Told {
            if self.is_spoken() {
                return None;
            }
            let path = self.question.strip_prefix("file ").filter(|path| !path.contains(' '));
            let hint = path.map(|path| format!("\n  to mean a folder, write `file {path}/ = {}`", self.answer)).unwrap_or_default();
            return Some(format!("told to agents, not checked: {self}{hint}"));
        }
        if let Some(path) = &self.nowhere {
            let hint = if path.contains(['/', ' ']) { String::new() } else { format!("\n  to mean a folder that comes later, write `{}/ = {}`", self.question, self.answer) };
            return Some(format!("taken as one long name, because there is no `{path}` here: {self}{hint}"));
        }
        self.vague().then(|| format!("checked only in what a session wrote: {self}\n  one word can mean many things; name a place to check the whole code: `{} in src/ = {}`", self.question, self.answer))
    }

    /// Whether the code may say this, in whatever words the line has it: `5`,
    /// `five`, `900000 (15 minutes)` or `15 minutes`.
    pub fn keeps(&self, pick: &Pick) -> bool {
        match self.subject {
            Subject::Value => match &self.amount {
                Some(amount) => amount.allows(pick, amount::unit(&self.name).1),
                // Zero and -1 are how code says that there is no limit.
                None => matches!(pick.answer.as_str(), "0" | "-1"),
            },
            Subject::Package | Subject::File => !refuses(&self.answer),
            Subject::Failure => self.answer == pick.answer,
            Subject::Told => true,
        }
    }

    fn covers(&self, file: &str) -> bool {
        self.place.as_ref().is_none_or(|place| holds(place, file))
    }

    pub fn is_spoken(&self) -> bool {
        self.answer.is_empty()
    }

    /// The line as it is kept in the file.
    fn line(&self) -> String {
        if self.is_spoken() {
            return format!("- {self}");
        }
        self.note.as_ref().map_or_else(|| self.to_string(), |note| format!("{self} # {note}"))
    }
}

impl std::fmt::Display for Rule {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        if self.is_spoken() { f.write_str(&self.question) } else { write!(f, "{} = {}", self.question, self.answer) }
    }
}

/// Every decision kept in one repository.
#[derive(Debug, Clone, Default)]
pub struct Settled(Vec<Rule>);

impl Settled {
    pub fn open(repo: &Path) -> anyhow::Result<Self> {
        let file = repo.join(FILE);
        match std::fs::read(&file) {
            // One wrong letter must not cost the other lines.
            Ok(bytes) => Ok(Self::read(&String::from_utf8_lossy(&bytes), repo)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).with_context(|| format!("cannot read {}", file.display())),
        }
    }

    pub fn read(text: &str, repo: &Path) -> Self {
        Self(plain(text).lines().filter(|line| !line.trim_start().starts_with('#')).filter_map(|line| Rule::read(line, repo)).collect())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn rules(&self) -> &[Rule] {
        &self.0
    }

    /// The line about this decision in this file: the one that names the
    /// nearest place, then the one with the very name. `lock = 15 minutes` is
    /// about `lock ms` too.
    pub fn about(&self, kind: Kind, pick: &Pick, file: &str) -> Option<&Rule> {
        let name = amount::unit(&pick.question).0;
        let same = |rule: &Rule| match (kind, rule.subject) {
            (Kind::Value, Subject::Value) => amount::unit(&rule.name).0 == name,
            (Kind::Package, Subject::Package) => packages::same(&rule.name, pick.question.trim_start_matches("package ")),
            (Kind::Failure, Subject::Failure) => true,
            _ => false,
        };
        let near = |rule: &&Rule| (rule.place.as_ref().map_or(0, |_| rule.question.len()), rule.name == pick.question);
        // Of two lines that say the same, the later one counts.
        self.0.iter().filter(|rule| same(rule) && rule.covers(file)).max_by_key(near)
    }
}

/// The text behind the mark that some editors put at the start of a file.
fn plain(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// Adds decisions to the file, each in place of an earlier answer to the same
/// question. What people wrote around them stays.
pub fn settle(repo: &Path, new: &[Rule]) -> anyhow::Result<PathBuf> {
    let file = repo.join(FILE);
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => "# Decisions the code should keep. `unsaid review` reports values that differ.\n".to_owned(),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", file.display())),
    };
    let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = plain(&text).lines().map(str::to_owned).collect();
    for rule in new {
        let same = |line: &String| !line.trim_start().starts_with('#') && Rule::read(line, repo).is_some_and(|other| other.question == rule.question);
        match lines.iter().position(same) {
            Some(at) => lines[at] = rule.line(),
            None => lines.push(rule.line()),
        }
    }
    std::fs::write(&file, lines.join(end) + end).with_context(|| format!("cannot write {}", file.display()))?;
    Ok(file)
}

/// How the code as it stands keeps what was settled, whoever wrote it.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Held {
    /// How many decisions the code keeps.
    pub kept: usize,
    /// Where it says something else.
    pub differs: Vec<Choice>,
    /// Settled, and nowhere in the code: renamed, or gone.
    pub missing: Vec<String>,
    /// Settled and named in the code, where its value could not be read; or a
    /// package, where the lists of the project could not.
    pub unread: Vec<String>,
    /// Names of one word, held only to what a session wrote.
    pub vague: Vec<String>,
    /// Told to the agents; no check can read them.
    pub unchecked: Vec<String>,
}

/// Compares the code of a project with what it settled.
pub fn hold(project: &Project) -> Held {
    let rules = project.settled.rules();
    if rules.is_empty() {
        return Held::default();
    }
    let top = project.top();
    let files = facts::files(&top);
    let mut look = Look { project, met: HashSet::new(), broken: HashSet::new(), unread: BTreeMap::new(), differs: Vec::new() };
    for rule in rules {
        match rule.subject {
            Subject::File => look.files(rule, &files),
            Subject::Package => look.packages(rule, &top, &files),
            _ => {}
        }
    }
    look.values(rules, &top, &files);
    look.sum(rules)
}

/// What was seen of the settled decisions so far, each by its question.
struct Look<'a> {
    project: &'a Project,
    met: HashSet<&'a str>,
    broken: HashSet<&'a str>,
    unread: BTreeMap<&'a str, String>,
    differs: Vec<Choice>,
}

impl<'a> Look<'a> {
    /// Notes that something a line is about stands in the code.
    fn meet(&mut self, rule: &'a Rule, kind: Kind, pick: Pick, file: &str, line: usize) {
        self.met.insert(&rule.question);
        if let Some(shown) = self.project.below(file).filter(|_| !rule.keeps(&pick)) {
            self.broken.insert(&rule.question);
            self.differs.push(Choice::new(kind, pick, shown, line, Some(rule.answer.clone())));
        }
    }

    fn files(&mut self, rule: &'a Rule, files: &[String]) {
        for file in files.iter().filter(|file| rule.covers(file)) {
            self.meet(rule, Kind::File, Pick { question: rule.question.clone(), answer: "there".into() }, file, 1);
        }
    }

    /// Every list of packages counts here, not only those a review reads.
    fn packages(&mut self, rule: &'a Rule, top: &Path, files: &[String]) {
        let (mut lists, mut other) = (0, None);
        for file in files.iter().filter(|file| rule.covers(file)) {
            if packages::is_unread(file) {
                other = other.or(Some(file));
            }
            if !facts::is_package_list(file) {
                continue;
            }
            lists += 1;
            let text = facts::read(&top.join(file)).unwrap_or_default();
            // Of the two names of one package on one line, one is enough.
            if let Some(package) = packages::listed(file, &text).into_iter().find(|package| packages::same(&package.name, &rule.name)) {
                self.meet(rule, Kind::Package, review::added_package(&package.name), file, package.line);
            }
        }
        if let Some(other) = other.filter(|_| lists == 0) {
            self.unread.insert(&rule.question, other.clone());
        }
    }

    fn values(&mut self, rules: &'a [Rule], top: &Path, files: &[String]) {
        let names = names(rules);
        let settled = &self.project.settled;
        let hides = |file: &str, code: &str| facts::may_hide(code) && rules.iter().any(|rule| rule.subject == Subject::Failure && rule.covers(file));
        for file in facts::sources(top, files).filter(|file| !packages::is_list(file)) {
            let Some(code) = facts::read(&top.join(file)) else { continue };
            // Reading every number of every file would take several times as long.
            let named = names.as_ref().is_some_and(|names| names.is_match(&code));
            if (!named && !hides(file, &code)) || self.project.made(file, &code) {
                continue;
            }
            for (kind, pick, line) in review::decisions(file, &code) {
                if let Some(rule) = settled.about(kind, &pick, file).filter(|rule| !rule.vague()) {
                    self.meet(rule, kind, pick, file, line);
                }
            }
            let notes = LazyCell::new(|| comments(file, &code));
            for (name, at) in names.iter().flat_map(|names| identifiers(names, &code)) {
                let Some(rule) = rules.iter().find(|rule| rule.subject == Subject::Value && amount::unit(&rule.name).0 == amount::unit(&name).0 && rule.covers(file)) else { continue };
                if !self.met.contains(rule.question.as_str()) && !self.unread.contains_key(rule.question.as_str()) && !within(&notes, at) {
                    self.unread.insert(&rule.question, format!("{file}:{}", code[..at].matches('\n').count() + 1));
                }
            }
        }
    }

    fn sum(self, rules: &[Rule]) -> Held {
        let mut out = Held { differs: self.differs, ..Held::default() };
        for rule in rules {
            // A line that wants something gone, or no error hidden, is kept by its absence.
            let absent = match rule.subject {
                Subject::Value => true,
                Subject::Package | Subject::File => !refuses(&rule.answer),
                Subject::Failure | Subject::Told => false,
            };
            let met = self.met.contains(rule.question.as_str());
            if rule.subject == Subject::Told {
                out.unchecked.push(rule.to_string());
            } else if rule.vague() {
                out.vague.push(rule.to_string());
            } else if let Some(place) = self.unread.get(rule.question.as_str()).filter(|_| !met) {
                out.unread.push(format!("{rule} ({place})"));
            } else if absent && !met {
                out.missing.push(rule.to_string());
            } else if !self.broken.contains(rule.question.as_str()) {
                out.kept += 1;
            }
        }
        out.differs.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
        out
    }
}

/// The whole names in the code that hold one of these, each with its place.
fn identifiers<'c>(names: &'c Regex, code: &'c str) -> impl Iterator<Item = (String, usize)> + 'c {
    names.find_iter(code).map(move |hit| {
        let part = |c: char| c.is_alphanumeric() || c == '_' || (c == '-' && hit.as_str().contains('-'));
        let start = code[..hit.start()].rfind(|c| !part(c)).map_or(0, |at| at + code[at..].chars().next().map_or(1, char::len_utf8));
        let end = code[hit.end()..].find(|c| !part(c)).map_or(code.len(), |length| hit.end() + length);
        (facts::question(&code[start..end]), hit.start())
    })
}

/// Finds the files that can hold one of the settled values, in whatever way
/// their names are written.
fn names(rules: &[Rule]) -> Option<Regex> {
    let wanted = rules.iter().filter(|rule| rule.subject == Subject::Value && !rule.vague());
    let names: Vec<String> = wanted.map(|rule| amount::unit(&rule.name).0.split(' ').map(regex::escape).collect::<Vec<_>>().join("[_-]*")).collect();
    (!names.is_empty()).then(|| Regex::new(&format!("(?i){}", names.join("|"))).expect("a valid pattern"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(question: &str, answer: &str) -> Pick {
        Pick { question: question.into(), answer: answer.into() }
    }

    fn rule(line: &str) -> Rule {
        Rule::read(line, Path::new("/nowhere")).unwrap()
    }

    fn read(text: &str) -> Settled {
        Settled::read(text, Path::new("/nowhere"))
    }

    fn answer<'a>(settled: &'a Settled, name: &str, file: &str) -> Option<&'a str> {
        settled.about(Kind::Value, &pick(name, "1"), file).map(|rule| rule.answer.as_str())
    }

    #[test]
    fn a_settled_answer_may_be_in_any_words() {
        let lock = pick("lock ms", "900000");
        for line in ["lock ms = 900000 (15 minutes)", "lock ms = 15 minutes", "lock = 15 minutes", "lock minutes = 15", "lock ms = 900000"] {
            assert!(rule(line).keeps(&lock), "{line}");
        }
        for line in ["lock ms = 10 minutes", "lock minutes = 900000", "lock ms = 5"] {
            assert!(!rule(line).keeps(&lock), "{line}");
        }
        let keeps = |line: &str, name: &str, value: &str| rule(line).keeps(&pick(name, value));
        assert!(!keeps("lock ms = 15 minutes", "lock ms", "15"), "15 milliseconds");
        assert!(keeps("max tries = five", "max tries", "5") && !keeps("max tries = 5", "max tries", "15"));
        assert!(keeps("rate limit = none", "rate limit", "0") && !keeps("rate limit = none", "rate limit", "100"));
        let settled = read("lock = 15 minutes");
        assert_eq!((answer(&settled, "lock ms", "a.ts"), answer(&settled, "lock size", "a.ts")), (Some("15 minutes"), None));
    }

    #[test]
    fn the_nearest_line_counts() {
        let settled = read("page size = 20\npage size in web/ = 50\npage size in web/admin.ts = 100\nlimit in server.ts = 7\n");
        for (file, wanted) in [("api/a.ts", "20"), ("web/a.ts", "50"), ("apps/web/a.ts", "50"), ("web/admin.ts", "100")] {
            assert_eq!(answer(&settled, "page size", file), Some(wanted), "{file}");
        }
        assert_eq!((answer(&settled, "limit", "api/server.ts"), answer(&settled, "limit", "a.ts")), (Some("7"), None));
    }

    #[test]
    fn a_line_says_what_it_can_be_held_to() {
        let subject = |line: &str| rule(line).subject;
        for (line, wanted) in [
            ("max retries = 5", Subject::Value),
            ("max wait in total = 5", Subject::Value),
            ("retry limit = none", Subject::Value),
            ("package limit = 5", Subject::Value),
            ("package @scope/kit = no", Subject::Package),
            ("package left-pad in web/ = no, we have our own", Subject::Package),
            ("file .github/workflows = no", Subject::File),
            ("on error = throw", Subject::Failure),
            ("on error in src/ = throw", Subject::Failure),
            ("file upload = no", Subject::Told),
            ("package manager = pnpm", Subject::Told),
            ("log requests = no", Subject::Told),
            ("api version = v2", Subject::Told),
            ("rate limit = per account", Subject::Told),
        ] {
            assert_eq!(subject(line), wanted, "{line}");
        }
        assert!(["max retries", " = 5"].iter().all(|line| Rule::read(line, Path::new("/nowhere")).is_none()));
    }

    #[test]
    fn names_of_files_and_packages_stay_as_they_are() {
        let kept = |line: &str| rule(line).to_string();
        assert_eq!(kept("package left-pad=no"), "package left-pad = no");
        assert_eq!(kept("file docs/My-Page.md = no"), "file docs/My-Page.md = no");
        assert_eq!(kept("MAX_TRIES in src/My-App.ts = 5"), "max tries in src/My-App.ts = 5");
        let settled = read("package left-pad = no");
        assert!(settled.about(Kind::Package, &pick("package left_pad", "added"), "Cargo.toml").is_some());
    }

    #[test]
    fn one_word_needs_a_place() {
        for (line, vague) in [("limit = 5", true), ("lock = 15 minutes", true), ("timeout ms = 5000", true), ("limit in src/ = 5", false), ("lock limit = 5", false), ("package zod = no", false)] {
            assert_eq!(rule(line).vague(), vague, "{line}");
        }
    }

    #[test]
    fn a_rule_may_be_kept_as_it_was_said() {
        let dir = tempfile::tempdir().unwrap();
        settle(dir.path(), &[Rule::spoken("money is always whole cents"), rule("max retries = 5")]).unwrap();
        settle(dir.path(), &[Rule::spoken("money is always whole cents")]).unwrap();
        let text = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert!(text.ends_with("\n- money is always whole cents\nmax retries = 5\n"), "{text}");
        assert_eq!(read(&text).rules().iter().map(Rule::to_string).collect::<Vec<_>>(), ["money is always whole cents", "max retries = 5"]);
    }

    #[test]
    fn settling_leaves_the_rest_of_the_file_alone() {
        let repo = tempfile::tempdir().unwrap();
        let file = repo.path().join(FILE);
        std::fs::write(&file, "# Agreed with support\nmaxTries = 5\n\n# Ask legal first\nlock ms = 900000\n").unwrap();
        let new = ["max tries = 3", "page size = 20", "page size in web/ = 50"].map(rule);
        settle(repo.path(), &new).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "# Agreed with support\nmax tries = 3\n\n# Ask legal first\nlock ms = 900000\npage size = 20\npage size in web/ = 50\n");
    }

    #[test]
    fn decisions_are_kept_under_one_name() {
        let repo = tempfile::tempdir().unwrap();
        for line in ["MAX_ATTEMPTS = 5", "lockMs=15 * 60_000"] {
            settle(repo.path(), &[rule(line)]).unwrap();
        }
        let kept: Vec<String> = Settled::open(repo.path()).unwrap().rules().iter().map(Rule::to_string).collect();
        assert_eq!(kept, ["max attempts = 5", "lock ms = 900000"]);
    }

    /// What holding a small project to `settled` finds, in words.
    fn held(settled: &str, files: &[(&str, &str)]) -> (Vec<String>, Held) {
        let repo = tempfile::tempdir().unwrap();
        for (file, text) in files.iter().chain(&[(FILE, settled)]) {
            let file = repo.path().join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        let held = hold(&Project::open(repo.path()).unwrap());
        (held.differs.iter().map(|choice| format!("{choice} {}:{} {}", choice.file, choice.line, choice.settled.as_deref().unwrap_or_default())).collect(), held)
    }

    #[test]
    fn the_code_is_held_to_every_line() {
        let settled = "max retries = 5\nlock window = 15 minutes\nmax gone = 9\nlimit = 3\ncurrency = EUR\npackage zod = no\npackage react = yes\nfile .github/workflows = no\non error = throw\n";
        let (found, held) = held(
            settled,
            &[
                ("src/a.ts", "const maxRetries = 3;\nconst LOCK_WINDOW_MS = 900_000;\nconst limit = 8;\n// maxRetries = 7\ntry { a() } catch {}\n"),
                ("src/b.rs", "const MAX_RETRIES: u8 = 5;\n#[cfg(test)]\nmod tests {\n    const MAX_RETRIES: u8 = 1;\n}\n"),
                ("package.json", "{\n  \"dependencies\": {\n    \"react\": \"19\",\n    \"zod\": \"4\"\n  }\n}\n"),
                (".github/workflows/release.yml", "on: push\n"),
                ("docs/a.md", "maxRetries = 2\n"),
                ("test/a.ts", "const maxRetries = 1;\n"),
                ("src/fixtures/a.ts", "const maxRetries = 1;\n"),
            ],
        );
        assert_eq!(
            found,
            ["file .github/workflows .github/workflows/release.yml:1 no", "package zod package.json:4 no", "max retries = 3 src/a.ts:1 5", "an error is ignored src/a.ts:5 throw"]
        );
        assert_eq!((held.kept, held.missing, held.vague, held.unchecked), (2, vec!["max gone = 9".to_owned()], vec!["limit = 3".to_owned()], vec!["currency = EUR".to_owned()]));
    }

    #[test]
    fn a_place_says_which_files_are_meant() {
        let files = [("web/a.ts", "const limit = 8;\nconst pageSize = 50;\n"), ("api/a.ts", "const limit = 9;\nconst pageSize = 20;\n")];
        let (found, held) = held("limit in web/ = 5\npage size = 20\npage size in web/ = 50\n", &files);
        assert_eq!(found, ["limit = 8 web/a.ts:1 5"]);
        assert_eq!((held.kept, held.missing.len(), held.vague.len()), (2, 0, 0));
    }
}

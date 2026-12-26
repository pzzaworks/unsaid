//! Prints what `review` found: for the terminal, for a pull request, or as data.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::review::{Choice, Covers, Kind, Review, Source};
use crate::settled::Held;

/// More rows of one kind than this, and nobody reads to the end.
const MOST: usize = 15;

/// The rows to show of a long list, and where the rest of them stands. A list
/// is cut by what matters most, a little of every file, and keeps its order.
fn cut(rows: Vec<&Choice>, all: bool) -> (Vec<&Choice>, Vec<String>) {
    let (mut shown, mut rest) = (Vec::new(), Vec::new());
    for part in rows.chunk_by(|a, b| a.kind == b.kind) {
        // Two or three more are quicker to read than to look up.
        if all || part.len() <= MOST + 3 {
            shown.extend(part);
            continue;
        }
        let mut order: Vec<usize> = (0..part.len()).collect();
        let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
        let nth: Vec<usize> = part.iter().map(|choice| *seen.entry(&choice.file).and_modify(|count| *count += 1).or_default()).collect();
        order.sort_by_key(|at| (part[*at].rank(), nth[*at]));
        let mut left = order.split_off(MOST);
        order.sort_unstable();
        left.sort_unstable();
        shown.extend(order.into_iter().map(|at| part[at]));
        rest.push(remainder(part[0].kind, left.into_iter().map(|at| part[at].file.as_str())));
    }
    (shown, rest)
}

/// `and 32 more hidden errors: 25 in server/lib, 4 in src and 3 elsewhere`
fn remainder<'a>(kind: Kind, files: impl Iterator<Item = &'a str>) -> String {
    const NAMED: usize = 3;
    let mut folders: BTreeMap<&str, usize> = BTreeMap::new();
    files.for_each(|file| *folders.entry(file.rsplit_once('/').map_or(".", |(folder, _)| folder)).or_default() += 1);
    let total: usize = folders.values().sum();
    let mut folders: Vec<(&str, usize)> = folders.into_iter().collect();
    folders.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let elsewhere: usize = folders.iter().skip(NAMED).map(|(_, count)| count).sum();
    let mut parts: Vec<String> = folders.iter().take(NAMED).map(|(folder, count)| format!("{count} in {folder}")).collect();
    parts.extend((elsewhere > 0).then(|| format!("{elsewhere} elsewhere")));
    let what = match kind {
        Kind::Value => "values",
        Kind::Package => "packages",
        Kind::Failure => "hidden errors",
        Kind::Assumption => "assumptions",
        Kind::File => "files",
    };
    format!("and {total} more {what}: {}", parts.join(", "))
}

/// Everything one run of `review` has to say.
#[derive(Serialize)]
pub struct Report {
    #[serde(flatten)]
    pub review: Option<Review>,
    /// How the code as it stands keeps what was settled, when that was asked.
    #[serde(rename = "check", skip_serializing_if = "Option::is_none")]
    pub held: Option<Held>,
}

/// `1 commit`, `2 commits`.
fn count(number: usize, what: &str) -> String {
    format!("{number} {what}{}", if number == 1 { "" } else { "s" })
}

/// The start of a session's id, as `--session` takes it. Only a random id is
/// told apart by its start; ids made from the time share theirs.
fn short(id: &str) -> &str {
    let random = id.len() == 36 && id.as_bytes()[14] == b'4' && id.chars().all(|c| c == '-' || c.is_ascii_hexdigit());
    if random { &id[..8] } else { id }
}

fn age(covers: &Covers) -> String {
    let are = if covers.later_commits == 1 { "is" } else { "are" };
    format!("session of {}; {} since then {are} not covered", covers.day, count(covers.later_commits, "commit"))
}

impl Report {
    /// Where the code is not what was settled, once each: the check of the
    /// whole code and the session may both have seen it.
    pub fn differs(&self) -> Vec<&Choice> {
        let mut out: Vec<&Choice> = self.held.iter().flat_map(|held| &held.differs).collect();
        for choice in self.decided().filter(|choice| choice.settled.is_some()) {
            if !out.iter().any(|other| (&other.file, other.line, &other.question, &other.answer) == (&choice.file, choice.line, &choice.question, &choice.answer)) {
                out.push(choice);
            }
        }
        out
    }

    fn decided(&self) -> impl Iterator<Item = &Choice> {
        self.review.iter().flat_map(|review| review.choices.iter().chain(&review.unexplained))
    }

    /// The new decisions worth showing, and how many are left out.
    fn open<'a>(&'a self, choices: impl Fn(&'a Review) -> &'a [Choice], all: bool) -> (Vec<&'a Choice>, usize) {
        let open = self.review.iter().flat_map(choices).filter(|choice| choice.settled.is_none());
        let (shown, hidden): (Vec<&Choice>, Vec<&Choice>) = open.partition(|choice| all || choice.rule);
        (shown, hidden.len())
    }

    /// What the check has to say beside the differences.
    fn notes(&self) -> Vec<String> {
        let Some(held) = self.held.as_ref().filter(|held| **held != Held::default()) else { return Vec::new() };
        let mut out = vec![format!("{} of `.unsaid` kept", count(held.kept, "decision"))];
        for (title, lines) in [("nowhere in the code", &held.missing), ("named here, but its value could not be read", &held.unread), ("one word, so only checked in what a session wrote", &held.vague), ("told to agents, not checked", &held.unchecked)] {
            out.extend((!lines.is_empty()).then(|| format!("{title}: {}", lines.join("; "))));
        }
        out
    }

    pub fn print(&self, all: bool) {
        if let Some(review) = &self.review {
            let from = format!("{} from you, {} from the project", review.told, review.read);
            match &review.source {
                Source::Session { agent, session, covers, .. } => {
                    println!("{agent} {}: {from}, {} decided by the agent", short(session), review.choices.len());
                    covers.iter().for_each(|covers| println!("{}", age(covers)));
                }
                Source::Change { since } => {
                    println!("since {}: {}, {}, {}", since.commit, count(since.commits, "commit"), count(since.uncommitted, "uncommitted file"), count(since.sessions.len(), "session"));
                    println!("{from}, {} decided by an agent, {} that no session explains", review.choices.len(), review.unexplained.len());
                }
            }
            println!();
        }
        let mut short = false;
        let mut part = |title: &str, rows: Vec<&Choice>, all: bool| {
            if rows.is_empty() {
                return;
            }
            println!("{title}");
            let (rows, rest) = cut(rows, all);
            for choice in rows {
                let earlier = choice.settled.as_ref().map(|answer| format!("  you decided {answer}")).unwrap_or_default();
                println!("  {:<44} {}:{}{earlier}", choice.to_string(), choice.file, choice.line);
            }
            rest.iter().for_each(|rest| println!("  {rest}"));
            short |= !rest.is_empty();
            println!();
        };
        part("Not what you decided", self.differs(), true);
        let (known, hidden) = self.open(|review| &review.choices, all);
        let (mentioned, silent): (Vec<&Choice>, Vec<&Choice>) = known.into_iter().partition(|choice| choice.mentioned);
        part("Decided, and never mentioned to you", silent, all);
        part("Decided, and mentioned", mentioned, all);
        let (unexplained, more) = self.open(|review| &review.unexplained, all);
        part("In the change, and no session explains it", unexplained, all);
        if self.review.as_ref().is_some_and(|review| !review.tested) {
            println!("No test was written");
        }
        if hidden + more > 0 {
            println!("{} smaller left out, see all with --all", hidden + more);
        } else if short {
            println!("See all with --all");
        }
        self.notes().iter().for_each(|note| println!("{note}"));
    }

    /// The review for the people who read the pull request.
    pub fn page(&self, all: bool) -> String {
        let cell = |text: &str| text.replace('|', "\\|").replace('`', "'");
        let source = self.review.as_ref().map(|review| &review.source);
        let (title, none, some) = match source {
            Some(Source::Session { .. }) => ("What the agent decided".to_owned(), "Nothing that was not asked for.", "Nobody asked for these. Is each one what you want?"),
            Some(Source::Change { since }) => (format!("What was decided since `{}`", cell(&since.commit)), "Nothing that was not asked for.", "Nobody asked for these. Is each one what you want?"),
            None => ("The code and `.unsaid`".to_owned(), "The code says nothing else than the project settled.", "The project settled on something else. Which of the two is right?"),
        };
        let mut out = format!("### {title}\n\n");
        if let Some(Source::Session { covers: Some(covers), .. }) = source {
            let age = age(covers);
            out.push_str(&format!("{}{}.\n\n", age[..1].to_uppercase(), &age[1..]));
        }
        let (known, hidden) = self.open(|review| &review.choices, all);
        let (unexplained, more) = self.open(|review| &review.unexplained, all);
        let hidden = hidden + more;
        let ((known, mut rest), (unexplained, others)) = (cut(known, all), cut(unexplained, all));
        rest.extend(others);
        let named = |choice: &Choice| if choice.mentioned { "named by the agent" } else { "not named by the agent" }.to_owned();
        let rows = self.differs().into_iter().map(|choice| (choice, format!("the project settled on `{}`", cell(choice.settled.as_deref().unwrap_or_default()))));
        let rows: Vec<(&Choice, String)> =
            rows.chain(known.into_iter().map(|choice| (choice, named(choice)))).chain(unexplained.into_iter().map(|choice| (choice, "no session explains it".to_owned()))).collect();
        if !rows.is_empty() {
            out.push_str(&format!("{some}\n\n| Decision | Where | |\n| --- | --- | --- |\n"));
        } else if hidden == 0 {
            out.push_str(&format!("{none}\n"));
        }
        for (choice, note) in rows {
            out.push_str(&format!("| `{}` | `{}:{}` | {note} |\n", cell(&choice.to_string()), cell(&choice.file), choice.line));
        }
        if !rest.is_empty() {
            out.push_str(&format!("\n{}\n", rest.iter().map(|rest| format!("- {}\n", cell(rest))).collect::<String>().trim_end()));
            out.push_str(if hidden > 0 { "" } else { "\n`unsaid review --all` lists them.\n" });
        }
        if hidden > 0 {
            let gap = if out.ends_with("\n\n") { "" } else { "\n" };
            out.push_str(&format!("{gap}{hidden} smaller {} left out; `unsaid review --all` lists them.\n", if hidden == 1 { "choice" } else { "choices" }));
        }
        if self.review.as_ref().is_some_and(|review| !review.tested) {
            out.push_str("\nNo test was written.\n");
        }
        let notes = self.notes();
        if !notes.is_empty() {
            out.push_str(&format!("\n{}\n", notes.iter().map(|note| format!("- {}\n", note.replace('|', "\\|"))).collect::<String>().trim_end()));
        }
        let from = match source {
            Some(Source::Session { session, .. }) => format!("From the log of session `{}`, by", short(session)),
            Some(Source::Change { since }) => format!("From {} and {}, by", count(since.commits, "commit"), count(since.sessions.len(), "session")),
            None => "By".to_owned(),
        };
        out + &format!("\n<sub>{from} [Unsaid](https://unsaid.pzza.works)</sub>\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facts::Pick;

    fn value(question: &str, file: &str, line: usize) -> Choice {
        Choice::new(Kind::Value, Pick { question: question.into(), answer: "7".into() }, file.into(), line, None)
    }

    #[test]
    fn a_long_list_keeps_what_matters_and_says_where_the_rest_is() {
        let mut all: Vec<Choice> = (1..=20).map(|line| value("max queue", "src/a.ts", line)).collect();
        all.extend([value("max width", "src/a.ts", 30), value("max", "lib/b.ts", 1), value("max retries", "lib/b.ts", 2)]);
        all.push(Choice::new(Kind::Failure, Pick { question: "on error".into(), answer: "ignored".into() }, "c.ts".into(), 5, None));
        let (shown, rest) = cut(all.iter().collect(), false);
        assert_eq!(shown.len(), MOST + 1);
        assert!(shown.iter().any(|choice| choice.question == "max retries") && !shown.iter().any(|choice| matches!(choice.question.as_str(), "max" | "max width")));
        assert!(shown.windows(2).all(|two| two[0].kind != two[1].kind || (two[0].file == two[1].file && two[0].line < two[1].line) || two[0].file != two[1].file), "in the order they came");
        assert_eq!(rest, ["and 8 more values: 7 in src, 1 in lib"]);
        let spread: Vec<Choice> = (0..30).map(|at| value("max queue", if at < 25 { "a.ts" } else { "b.ts" }, at)).collect();
        assert_eq!(cut(spread.iter().collect(), false).0.iter().filter(|choice| choice.file == "b.ts").count(), 5, "every file has a say");
        assert_eq!(cut(all.iter().collect(), true), (all.iter().collect(), Vec::new()));
        assert!(cut(all[..MOST + 3].iter().collect(), false).1.is_empty(), "three more are no reason to cut");
    }
}

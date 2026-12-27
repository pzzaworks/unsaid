//! unsaid: the decisions your prompt left to the agent.

mod agents;
mod amount;
mod change;
mod comments;
mod facts;
mod folder;
mod git;
mod lasting;
mod noted;
mod packages;
mod plan;
mod report;
mod review;
mod run;
mod said;
mod script;
mod settled;
mod split;
mod spoken;

use std::collections::BTreeSet;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use agent_sessions::setup::{self, Moment};
use agent_sessions::{Event, EventKind, Session, Source as Log, hook, parse, skill};
use anyhow::{Context, bail};
use clap::{Args, Parser, Subcommand};

use agents::{AGENTS, Runner};
use report::Report;
use review::{Choice, Kind, Project, Projects, Review, Source, UNHEARD, Witness};
use run::{Candidate, Plan};
use settled::{Rule, Settled};
use split::{Attempt, Decision, Nature, Reading};

#[derive(Parser)]
#[command(version, about = "Tells agents what you said before, and tells you what they decided alone")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct Format {
    /// Print the open questions as a list to answer and add to the prompt.
    #[arg(long, conflicts_with = "json")]
    brief: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct Look {
    /// A shell command to run in every result; its output is compared too.
    #[arg(long = "probe")]
    probes: Vec<String>,
    #[command(flatten)]
    format: Format,
}

#[derive(Subcommand)]
enum Command {
    /// Run the prompt with every agent, each in its own copy of HEAD.
    Ask {
        prompt: String,
        /// Agents to run: `claude`, `opencode:some/model`, or `name=cmd {prompt}`.
        #[arg(long, required = true)]
        agents: Vec<String>,
        /// Attempts per agent. Two or more tell a habit from a coin flip.
        #[arg(long, short = 'n', default_value_t = 1)]
        times: usize,
        #[arg(long, default_value_t = 4)]
        jobs: usize,
        /// Minutes before an attempt is stopped.
        #[arg(long, default_value_t = 15)]
        limit: u64,
        #[arg(long, default_value = ".")]
        repo: PathBuf,
        /// Keep the copies and logs in this new folder.
        #[arg(long)]
        keep: Option<PathBuf>,
        #[command(flatten)]
        look: Look,
    },
    /// Ask every agent only for the decisions it would make, without any code.
    Plan {
        prompt: String,
        /// Agents to ask: `claude`, `opencode:some/model`, or `name=cmd {prompt}`.
        #[arg(long, required = true)]
        agents: Vec<String>,
        /// Answers per agent. Two or more tell a habit from a coin flip.
        #[arg(long, short = 'n', default_value_t = 1)]
        times: usize,
        #[arg(long, default_value_t = 4)]
        jobs: usize,
        /// Minutes before an agent is stopped.
        #[arg(long, default_value_t = 5)]
        limit: u64,
        #[arg(long, default_value = ".")]
        repo: PathBuf,
        #[command(flatten)]
        format: Format,
    },
    /// Read a session that already ran: what the agent decided and you never said.
    Review {
        /// A session id, or its start. The newest session that wrote code by default.
        #[arg(long)]
        session: Option<String>,
        /// Read everything that changed since this commit or branch, whoever wrote it.
        #[arg(long, value_name = "REF", conflicts_with = "session")]
        since: Option<String>,
        /// Show every value, not only limits, times, sizes and money.
        #[arg(long)]
        all: bool,
        /// Hold the whole code to `.unsaid`. Exits with 0 when it is kept, 1 when the code differs, 2 when there is nothing to look at.
        #[arg(long)]
        check: bool,
        #[arg(long, default_value = ".")]
        repo: PathBuf,
        #[arg(long)]
        json: bool,
        /// Print Markdown, for a pull request.
        #[arg(long, conflicts_with = "json")]
        markdown: bool,
    },
    /// A stop hook: has the agent tell you what it decided before it finishes.
    Gate,
    /// A start and prompt hook: tells the agent what you said in earlier sessions here, and what `.unsaid` settles.
    Nudge {
        #[arg(long)]
        agent: String,
    },
    /// Keep decisions in `.unsaid`. Without any, it shows the rules you said in earlier sessions, to keep some of them.
    Settle {
        /// For example `"max attempts = 5"`, `"limit in src/ = 20"`, `"package zod = no"` or `"file .github/workflows = no"`.
        decisions: Vec<String>,
        /// Keep these of the rules you said, by their number in the list.
        #[arg(long, value_delimiter = ',', value_name = "NUMBER")]
        said: Vec<usize>,
        #[arg(long, default_value = ".")]
        repo: PathBuf,
    },
    /// Show what you said in earlier sessions of this project, as the next agent hears it.
    Said {
        /// Only what holds these words, or shares the rarest of them.
        words: Vec<String>,
        /// Stop telling agents the messages that hold the words.
        #[arg(long, requires = "words")]
        forget: bool,
        /// Also why agents hear each message, or why not.
        #[arg(long, conflicts_with = "forget")]
        why: bool,
        #[arg(long, default_value = ".")]
        repo: PathBuf,
    },
    /// Read results you already have: folders that started from the same base.
    Compare {
        #[arg(long)]
        base: PathBuf,
        /// `agent#1=path` groups attempts by agent; a bare path stands alone.
        #[arg(required = true, num_args = 2..)]
        results: Vec<String>,
        /// The prompt they were given, to tell what it said from what it did not.
        #[arg(long, default_value = "")]
        prompt: String,
        #[command(flatten)]
        look: Look,
    },
    /// List the agents this tool can start.
    Agents,
    /// Set unsaid up for your coding agents: a skill and a start hook for before the work, a stop hook for after it.
    Init {
        /// Only these agents, for example `claude,codex`.
        #[arg(long = "agent", value_delimiter = ',', conflicts_with = "project")]
        agents: Vec<String>,
        /// Only the skill, in this project's folders rather than your home folder.
        #[arg(long)]
        project: bool,
        /// Take it out again.
        #[arg(long)]
        remove: bool,
    },
}

fn main() -> ExitCode {
    agent_sessions::allow_closed_pipe();
    // 1 is an answer of `review --check`, so a failure is something else.
    start().unwrap_or_else(|error| {
        eprintln!("Error: {error:?}");
        ExitCode::from(2)
    })
}

fn start() -> anyhow::Result<ExitCode> {
    match Cli::parse().command {
        Command::Agents => {
            for agent in AGENTS {
                let state = if agents::installed(agent.command[0]).is_some() { "installed" } else { "-" };
                let proof = if agent.proven { "tested" } else { "" };
                println!("{:<12} {state:<10} {proof:<7} {}", agent.id, agent.command.join(" "));
            }
        }
        Command::Ask { prompt, agents, times, jobs, limit, repo, keep, look } => {
            let (runners, repo, folder) = ready(&agents, times, &repo, false)?;
            let temporary = tempfile::Builder::new().prefix("unsaid-").tempdir()?;
            let work = match &keep {
                Some(dir) => {
                    std::fs::create_dir(dir).with_context(|| format!("{} must be a new folder", dir.display()))?;
                    dir.canonicalize()?
                }
                None => temporary.path().canonicalize()?,
            };
            run::end_with_me(temporary.path(), &work)?;
            eprintln!("{} attempts", runners.len() * times);
            let plan = Plan { repo: &repo, folder: &folder, prompt: &prompt, runners: &runners, times, jobs, limit: Duration::from_secs(limit * 60), work: &work, apart: false };
            let mut candidates = run::run(&plan)?;
            // One result alone says nothing, and it was the expensive part.
            if let [only] = &candidates[..]
                && let Some(runner) = runners.iter().find(|runner| runner.name == only.agent)
            {
                eprintln!("only {} finished, running it again", only.name);
                let work = work.join("again");
                std::fs::create_dir(&work)?;
                let more = run::run(&Plan { runners: std::slice::from_ref(runner), times: 1, work: &work, ..plan })?;
                candidates.extend(more.into_iter().map(|other| Candidate { name: format!("{} again", other.agent), ..other }));
            }
            if candidates.len() < 2 {
                bail!("fewer than two attempts finished, so there is nothing to compare");
            }
            show(&read(&candidates, &look.probes, &prompt), &look.format)?;
        }
        Command::Plan { prompt, agents, times, jobs, limit, repo, format } => {
            let (runners, repo, folder) = ready(&agents, times, &repo, true)?;
            let temporary = tempfile::Builder::new().prefix("unsaid-").tempdir()?;
            let work = temporary.path().canonicalize()?;
            run::end_with_me(temporary.path(), &work)?;
            let asked = plan::instruction(&prompt);
            eprintln!("{} plans", runners.len() * times);
            let plan = Plan { repo: &repo, folder: &folder, prompt: &asked, runners: &runners, times, jobs, limit: Duration::from_secs(limit * 60), work: &work, apart: true };
            let mut answers = stated(&plan)?;
            // An agent that is installed but not signed in should not cost the
            // other one its plan, so whoever answered is asked once more.
            if let [only] = &answers[..]
                && let Some(runner) = runners.iter().find(|runner| runner.name == only.agent)
            {
                eprintln!("only {} answered, asking it again", only.agent);
                let work = work.join("again");
                std::fs::create_dir(&work)?;
                let more = stated(&Plan { runners: std::slice::from_ref(runner), times: 1, work: &work, ..plan })?;
                answers.extend(more.into_iter().map(|answer| plan::Answer { name: format!("{} again", answer.agent), ..answer }));
            }
            if answers.len() < 2 {
                bail!("fewer than two agents stated their decisions, so there is nothing to compare");
            }
            show(&plan::read(&answers, &prompt), &format)?;
        }
        Command::Compare { base, results, prompt, look } => {
            let base = base.canonicalize().context("the base folder")?;
            let candidate = |result: &String| -> anyhow::Result<Candidate> {
                let named = result.split_once('=').filter(|_| !Path::new(result).is_dir());
                let (name, path) = named.unwrap_or((result, result));
                let dir = Path::new(path).canonicalize().with_context(|| format!("cannot open {path}"))?;
                Ok(Candidate { name: name.into(), agent: name.split('#').next().unwrap_or(name).into(), dir, base: base.clone(), folder: PathBuf::new() })
            };
            let candidates = results.iter().map(candidate).collect::<anyhow::Result<Vec<_>>>()?;
            show(&read(&candidates, &look.probes, &prompt), &look.format)?;
        }
        Command::Review { session, since, all, check, repo, json, markdown } => {
            let project = Arc::new(Project::open(&folder(&repo)?)?);
            let place = project.root().display().to_string();
            let settled = !project.settled.is_empty();
            let held = check.then(|| settled::hold(&project));
            let review = match &since {
                Some(commit) => Some(changed(&project, commit)?),
                None => newest(&project, session.as_deref()),
            };
            if review.is_none() {
                if let Some(id) = session {
                    bail!("no session {id} left a decision in the code of {place}");
                }
                if check && !settled {
                    bail!("nothing to check: {place} has no decision in `.unsaid`, and no session left one in its code");
                }
                eprintln!("no session left a decision in the code of {place}");
            } else if check && !settled {
                eprintln!("nothing is settled in `.unsaid` yet");
            }
            let made = project.skipped();
            if let [first, rest @ ..] = made.as_slice() {
                let (more, left) = rest.split_at(rest.len().min(2));
                let names = [first].into_iter().chain(more).map(String::as_str).collect::<Vec<_>>().join(", ");
                let left = if left.is_empty() { String::new() } else { format!(" and {} more", left.len()) };
                eprintln!("left out, because a tool made them: {names}{left}. If you wrote one, mark it `linguist-generated=false` in .gitattributes");
            }
            let report = Report { review, held };
            let empty = report.review.is_none() && report.held.is_none();
            if json {
                println!("{}", if empty { "null".to_owned() } else { serde_json::to_string_pretty(&report)? });
            } else if markdown && !empty {
                print!("{}", report.page(all));
            } else if !empty {
                report.print(all);
            }
            if check && !report.differs().is_empty() {
                return Ok(ExitCode::FAILURE);
            }
        }
        command @ (Command::Gate | Command::Nudge { .. }) => {
            let mut payload = String::new();
            std::io::stdin().read_to_string(&mut payload)?;
            if setup::is_second("unsaid") {
                return Ok(ExitCode::SUCCESS);
            }
            // The agent's work goes on whatever happens here.
            match if let Command::Nudge { agent } = &command { nudge(agent, &payload) } else { gate(&payload) } {
                Ok(Some(answer)) => println!("{answer}"),
                Ok(None) => {}
                Err(error) => eprintln!("unsaid: {error:#}"),
            }
        }
        Command::Said { words, forget, why, repo } => {
            let (repo, words) = (hook::project(&folder(&repo)?), words.join(" "));
            if why {
                for (saying, reasons) in said::why(&repo, &words) {
                    println!("{}", said::line(&saying));
                    reasons.iter().for_each(|reason| println!("    {reason}"));
                }
                return Ok(ExitCode::SUCCESS);
            }
            let found = if forget { said::forget(&repo, &words)? } else { said::find(&repo, &words) };
            if found.is_empty() {
                eprintln!("nothing you said in {} is on this machine{}", repo.display(), if words.is_empty() { String::new() } else { format!(" with \"{words}\"") });
            } else if forget {
                println!("agents no longer hear:");
            }
            found.iter().for_each(|saying| println!("{}", said::line(saying)));
        }
        Command::Settle { decisions, said, repo } => {
            let repo = hook::project(&folder(&repo)?);
            let read = |line: &String| Rule::read(line, &repo).with_context(|| format!("write `{line}` as `name = value`"));
            let mut rules = decisions.iter().map(read).collect::<anyhow::Result<Vec<_>>>()?;
            if !said.is_empty() || rules.is_empty() {
                rules.extend(spoken(&repo, said)?);
            }
            if rules.is_empty() {
                return Ok(ExitCode::SUCCESS);
            }
            println!("kept in {}", settled::settle(&repo, &rules)?.display());
            rules.iter().filter_map(Rule::limits).for_each(|limits| println!("{limits}"));
        }
        Command::Init { agents, project: false, remove } => hooks(&agents, remove)?,
        Command::Init { project: true, remove, .. } => {
            let here = std::env::current_dir()?;
            let folders = skill::folders(here.ancestors().find(|dir| dir.join(".git").exists()).unwrap_or(&here));
            let left = if remove { skill::remove("unsaid", &folders) } else { skill::install("unsaid", SKILL, &folders) };
            if left > 0 {
                return Ok(ExitCode::FAILURE);
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// The rules the user said and has not kept yet: those with these numbers, or
/// the ones they choose from the list. Without a terminal the list is all there is.
fn spoken(repo: &Path, mut wanted: Vec<usize>) -> anyhow::Result<Vec<Rule>> {
    let settled = Settled::open(repo)?;
    let kept = |text: &str| settled.rules().iter().any(|rule| rule.question.eq_ignore_ascii_case(text));
    let rules: Vec<said::Saying> = said::rules(repo, BRIEF_RULE).into_iter().filter(|rule| !kept(&rule.text)).collect();
    if rules.is_empty() {
        eprintln!("no rule that you said in {} is waiting to be kept", repo.display());
        return Ok(Vec::new());
    }
    if wanted.is_empty() {
        println!("You said this in earlier sessions. Kept in `.unsaid`, it holds for everyone who works here:");
        for (at, rule) in rules.iter().enumerate() {
            println!("{:>3}  {}  {}", at + 1, rule.at.get(..10).unwrap_or_default(), rule.text);
        }
        if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
            println!("`unsaid settle --said 1,3` keeps the first and the third.");
            return Ok(Vec::new());
        }
        print!("Keep which? (1 3 4, or enter for none) ");
        std::io::stdout().flush()?;
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer)?;
        let numbers = answer.split([' ', ',']).map(str::trim).filter(|number| !number.is_empty());
        wanted = numbers.map(|number| number.parse().with_context(|| format!("`{number}` is not a number of the list"))).collect::<anyhow::Result<_>>()?;
    }
    let pick = |number: usize| number.checked_sub(1).and_then(|at| rules.get(at)).map(|rule| Rule::spoken(&rule.text)).with_context(|| format!("the list has no number {number}"));
    wanted.into_iter().map(pick).collect()
}

/// Goes through the conversations that may have touched a project, each with its subagents.
fn conversations<T: Send>(repo: &Path, wanted: impl Fn(&Session) -> bool + Sync, read: impl Fn(&Session, &[Session]) -> Option<T> + Sync) -> Vec<T> {
    let logs = main_logs(repo);
    agent_sessions::map_sources(&logs, &[repo], |session| {
        let part = session.sidechain || !wanted(session);
        (!part).then(|| read(session, &side(&logs, session))).flatten()
    })
    .0
}

/// The logs that may concern a project. A subagent hears from another agent,
/// so its log is read with the conversation it worked for.
fn main_logs(repo: &Path) -> Vec<Log> {
    agent_sessions::discover(&[repo]).into_iter().filter(|source| !source.is_helper()).collect()
}

fn side(logs: &[Log], session: &Session) -> Vec<Session> {
    let log = logs.iter().find(|log| log.file.file_stem().is_some_and(|stem| stem == session.id.as_str()));
    log.map(|log| helpers(&log.file)).unwrap_or_default()
}

/// The review of one session: the newest that wrote code here, or the one asked for.
fn newest(project: &Arc<Project>, id: Option<&str>) -> Option<Review> {
    let asked = |session: &Session| id.is_none_or(|id| session.id.starts_with(id));
    let logs = main_logs(project.root());
    let (at, mut review, trace) = agent_sessions::latest(logs.clone(), &[project.root()], |session| {
        if session.sidechain || !asked(session) {
            return None;
        }
        let (review, trace) = review::review(session, &side(&logs, session), &mut Projects::one(Arc::clone(project)))?;
        let at = review::ended(session);
        Some((at.clone(), (at, review, trace)))
    })?;
    if let Source::Session { covers, .. } = &mut review.source {
        *covers = change::covers(project, at.as_deref(), &trace);
    }
    Some(review)
}

/// The review of everything that changed since a commit, explained by the sessions on this machine.
fn changed(project: &Arc<Project>, commit: &str) -> anyhow::Result<Review> {
    let change = change::since(project, commit)?;
    let witnesses = conversations(project.root(), |_| true, |session, side| {
        let trace = review::trace(session, side, &mut Projects::one(Arc::clone(project))).into_iter().next()?;
        let recent = review::ended(session).is_some_and(|at| at >= change.at);
        Some(Witness { session: session.id.clone(), trace, recent })
    });
    Ok(review::explain(project, change.since, change.tested, change.fresh, &witnesses))
}

/// The subagents that worked for the conversation in `log`.
fn helpers(log: &Path) -> Vec<Session> {
    agent_sessions::helpers(log).iter().filter_map(|file| parse::claude(file).ok()).collect()
}

/// Agents that pass on what a hook says to a request.
const TOLD: [&str; 7] = ["claude", "codex", "opencode", "gemini", "qwen", "droid", "codebuddy"];

/// Agents whose transcript a stop hook can read.
const GATED: [&str; 2] = ["claude", "codex"];

/// Tells coding agents when to ask before they build.
const SKILL: &str = include_str!("skill.md");

/// The repository that was named, by its whole path.
fn folder(repo: &Path) -> anyhow::Result<PathBuf> {
    repo.canonicalize().with_context(|| format!("{} is not a folder", repo.display()))
}

/// Adds the hooks and the skill to the agents on this machine, or takes them out.
fn hooks(agents: &[String], remove: bool) -> anyhow::Result<()> {
    setup::init("unsaid", SKILL, agents, remove, |host| {
        let mut wishes = vec![(Moment::Start, format!("nudge --agent {}", host.id))];
        // A subagent writes code too, and hears nothing of what its caller was told.
        wishes.push((Moment::Helper, format!("nudge --agent {}", host.id)));
        wishes.extend(TOLD.contains(&host.id).then(|| (Moment::Prompt, format!("nudge --agent {}", host.id))));
        wishes.extend(GATED.contains(&host.id).then(|| (Moment::Stop, "gate".into())));
        wishes
    })
}

/// Tells an agent, as its session starts, what the user said here before and what the project has settled.
/// With a request, it adds what the user said about that.
fn nudge(agent: &str, payload: &str) -> anyhow::Result<Option<String>> {
    /// More than this at every start would cost more than it saves.
    const MOST: usize = 40;
    if std::env::var_os("UNSAID_RUN").is_some() {
        return Ok(None);
    }
    let payload: serde_json::Value = serde_json::from_str(payload).context("the hook payload is not JSON")?;
    let folder = payload["cwd"].as_str().or_else(|| payload["workspace_roots"][0].as_str()).unwrap_or(".");
    let repo = hook::project(Path::new(folder));
    if let Some(asked) = payload["prompt"].as_str() {
        return Ok(said::recall(&repo, asked, &agent_sessions::seek::log(&payload)).map(|text| agent_sessions::reply::reply(agent, &payload, &text)));
    }
    let settled = Settled::open(&repo)?;
    let passed = |rule: &&Rule| if rule.is_spoken() { rule.question.chars().count() <= BRIEF_RULE } else { brief(&format!("- {rule}")) };
    let mut lines: Vec<String> = settled.rules().iter().filter(passed).map(|rule| format!("- {rule}")).collect();
    // A subagent hears from another agent, so there is nothing of the user for it to note.
    let ask = (payload["hook_event_name"] != "SubagentStart").then(|| noted::ASK.to_owned());
    let said = said::tell(&repo, lines.iter().chain(&ask).map(|line| line.chars().count() + 2).sum(), &said::begun(&payload));
    // A rule that is told in the words around it needs no second line.
    lines.retain(|line| line.contains(" = ") || !said.as_ref().is_some_and(|said| said.contains(&line[2..])));
    if lines.len() > MOST {
        let more = lines.len() - MOST;
        lines.truncate(MOST);
        lines.push(format!("- and {more} more in `.unsaid`"));
    }
    let own = (!lines.is_empty()).then(|| format!("This project keeps these decisions in `.unsaid`. Hold the code you write to them. Ask the user before you use another answer, and keep what they choose with `unsaid settle \"name = value\"`:\n{}", lines.join("\n")));
    let settled = own.into_iter().chain(below(Path::new(folder))).collect::<Vec<_>>().join("\n");
    let text = said.into_iter().chain(Some(settled).filter(|text| !text.is_empty())).chain(ask).collect::<Vec<_>>().join("\n\n");
    if text.is_empty() {
        return Ok(None);
    }
    Ok(Some(agent_sessions::reply::reply(agent, &payload, &text)))
}

/// Whether a text from `.unsaid` may be passed on to an agent. The file comes
/// with the repository, so only short answers get through, not a page of
/// someone's instructions.
fn brief(text: &str) -> bool {
    text.chars().count() <= 100
}

/// A rule in someone's own words is a sentence, so it may be a little longer.
const BRIEF_RULE: usize = 160;

/// Names the repositories directly in a folder that keep decisions, for an agent that starts above them.
fn below(folder: &Path) -> Option<String> {
    const MOST: usize = 10;
    let keeps = |dir: &PathBuf| dir.join(".git").exists() && Settled::open(dir).is_ok_and(|settled| !settled.is_empty());
    let folders = std::fs::read_dir(folder).ok()?.filter_map(Result::ok).map(|entry| entry.path()).filter(keeps);
    let mut names: Vec<String> = folders.filter_map(|dir| Some(format!("`{}`", dir.file_name()?.to_str()?))).filter(|name| name.len() <= 100 && !name.contains(char::is_control)).collect();
    names.sort_unstable();
    let more = names.len().saturating_sub(MOST);
    names.truncate(MOST);
    let more = if more > 0 { format!(" and {more} more") } else { String::new() };
    (!names.is_empty()).then(|| format!("These projects in this folder keep decisions in a file called `.unsaid`: {}{more}. Read that file before you write code in one of them, and hold the code to it.", names.join(", ")))
}

/// Reads a stop hook's payload. The answer sends the agent back once, to say
/// which choices it made. One it has named is not asked for again.
fn gate(payload: &str) -> anyhow::Result<Option<String>> {
    const MOST: usize = 8;
    let payload: serde_json::Value = serde_json::from_str(payload).context("the hook payload is not JSON")?;
    if std::env::var_os("UNSAID_RUN").is_some() {
        return Ok(None);
    }
    // A session can be told to keep no log.
    let Some(file) = payload["transcript_path"].as_str().map(PathBuf::from).filter(|file| file.is_file()) else { return Ok(None) };
    let codex = file.file_name().is_some_and(|name| name.to_string_lossy().starts_with("rollout-"));
    let mut session = if codex { parse::codex(&file)? } else { parse::claude(&file)? };
    // The last message may not have reached the transcript yet.
    if let Some(last) = payload["last_assistant_message"].as_str() {
        session.events.push(Event { cwd: None, at: None, kind: EventKind::Agent(last.to_owned()) });
    }
    let home = hook::project(session.cwd.as_deref().unwrap_or(Path::new(".")));
    let reviews = review::reviews(&session, &helpers(&file), &mut Projects::around(Project::open_anyway(&home)));
    // Agents hide errors often, so naming each would be noise. Those are for `review`.
    let telling = |choice: &Choice| matches!(choice.kind, Kind::Value | Kind::Package) && choice.rule && !choice.mentioned;
    let mut open: Vec<(&Path, &Choice)> = reviews.iter().flat_map(|(root, review)| review.choices.iter().map(|choice| (root.as_path(), choice))).collect();
    let rules = said::definite(&home);
    let held = spoken::hold(&session, &home, &open, &rules);
    let summary = || held.summary().map(|line| serde_json::json!({ "systemMessage": line }).to_string());
    // It was sent back once already.
    if payload["stop_hook_active"] == true {
        return Ok(summary());
    }
    let against = &held.against;
    // What you answered after the agent named it is not brought up again.
    open.retain(|(_, choice)| if choice.settled.is_some() { !choice.answered } else { telling(choice) });
    open.retain(|(_, choice)| choice.settled.is_some() || !held.said.contains(&choice.to_string()));
    open.retain(|(_, choice)| !against.iter().any(|line| line.starts_with(&format!("- {choice} in "))));
    if open.is_empty() && against.is_empty() {
        return Ok(summary());
    }
    open.sort_by_key(|(_, choice)| choice.settled.is_none());
    // Paths start where the agent did, so that two projects are told apart.
    let shown = |root: &Path, file: &str| {
        let file = root.join(file);
        file.strip_prefix(&home).unwrap_or(&file).display().to_string()
    };
    let mut lines: Vec<String> = open
        .iter()
        .take(MOST)
        .map(|(root, choice)| {
            let earlier = choice.settled.as_ref().map(|answer| if brief(answer) { format!(", but the user decided {answer}") } else { ", but `.unsaid` says something else".to_owned() }).unwrap_or_default();
            format!("- {choice} in {}:{}{earlier}", shown(root, &choice.file), choice.line)
        })
        .collect();
    if open.len() > MOST {
        // The agent may stand in a subfolder.
        let folders: BTreeSet<String> = open[MOST..].iter().map(|(root, _)| format!("`unsaid review --repo '{}'`", root.display().to_string().replace('\'', r"'\''"))).collect();
        lines.push(format!("- and {} more; {} lists them all", open.len() - MOST, folders.into_iter().collect::<Vec<_>>().join(" and ")));
    }
    let against = (!against.is_empty()).then(|| format!("This goes against what the user said in an earlier session. Put it right, unless the user has asked for it since, and say what you did:\n{}", against.join("\n")));
    let open = (!lines.is_empty()).then(|| format!(
        "{UNHEARD} Name each one in one short closing message, so the user can change it. Correct only those the user decided otherwise, unless the user has asked for the new value since; leave the rest of the code as it is.\n{}",
        lines.join("\n")
    ));
    let reason = [against, open].into_iter().flatten().collect::<Vec<_>>().join("\n\n");
    Ok(Some(serde_json::json!({ "decision": "block", "reason": reason }).to_string()))
}

/// Runs a plan and reads the decisions each attempt stated.
fn stated(plan: &Plan) -> anyhow::Result<Vec<plan::Answer>> {
    let mut answers = Vec::new();
    for candidate in run::run(plan)? {
        match plan::choices(&candidate.answer()?) {
            Some(choices) => answers.push(plan::Answer { name: candidate.name, agent: candidate.agent, choices }),
            None => eprintln!("  {} left out: no list of decisions in its answer", candidate.name),
        }
    }
    Ok(answers)
}

/// The agents to start, the repository and the folder in it to start them in,
/// once a run can begin.
fn ready(agents: &[String], times: usize, repo: &Path, plan: bool) -> anyhow::Result<(Vec<Runner>, PathBuf, PathBuf)> {
    let repo = folder(repo)?;
    run::outside(&repo)?;
    let runners = agents::specs(agents).iter().map(|spec| Runner::parse(spec, plan)).collect::<anyhow::Result<Vec<_>>>()?;
    for (at, runner) in runners.iter().enumerate() {
        if runners[..at].iter().any(|other| other.name == runner.name) {
            bail!("{} is named twice; use -n 2 for more attempts by one agent", runner.name);
        }
        let program = &runner.command[0];
        if !program.contains('/') && agents::installed(program).is_none() {
            bail!("{program} is not installed");
        }
    }
    if runners.len() * times < 2 {
        bail!("one attempt cannot disagree; add an agent or use -n 2");
    }
    let (repo, folder) = run::top(&repo)?;
    let open = git::uncommitted(&repo);
    if open > 0 {
        eprintln!("the copies hold the last commit, without your {open} uncommitted {}", if open == 1 { "file" } else { "files" });
    }
    Ok((runners, repo, folder))
}

fn read(candidates: &[Candidate], probes: &[String], prompt: &str) -> Reading {
    // Read first: a probe may leave files behind.
    let read = |candidate: &Candidate| Attempt { name: candidate.name.clone(), agent: candidate.agent.clone(), facts: facts::facts(&candidate.base, &candidate.dir), observed: facts::Answers::new() };
    let mut attempts: Vec<Attempt> = candidates.iter().map(read).collect();
    for probe in probes {
        let answers: Vec<Result<String, String>> = candidates.iter().map(|candidate| run::probe(probe, candidate, Duration::from_secs(60))).collect();
        // A command that works nowhere is a mistake in the command.
        if answers.iter().all(Result::is_err) {
            let why = answers.into_iter().find_map(Result::err).unwrap_or_default();
            eprintln!("`{probe}` fails in every result, so it compares nothing: {why}");
            continue;
        }
        for (attempt, answer) in attempts.iter_mut().zip(answers) {
            attempt.observed.insert(probe.clone(), answer.unwrap_or_else(|_| "(fails)".into()));
        }
    }
    split::read(&attempts, prompt)
}

fn show(reading: &Reading, format: &Format) -> anyhow::Result<()> {
    if format.json {
        println!("{}", serde_json::to_string_pretty(reading)?);
        return Ok(());
    }
    if format.brief {
        print!("{}", split::brief(reading));
        return Ok(());
    }
    let (unclear, split): (Vec<&Decision>, Vec<&Decision>) = reading.split.iter().partition(|decision| decision.nature == Nature::Unclear);
    println!("{} {} part on {} questions\n", reading.attempts.len(), if reading.planned { "plans" } else { "attempts" }, split.len());
    for decision in split {
        let nature = match decision.nature {
            Nature::CoinFlip => "  [coin flip]",
            Nature::Habit => "  [agent's habit]",
            Nature::Split => "  [split]",
            Nature::Unclear => "",
        };
        row(decision, nature);
    }
    if !unclear.is_empty() {
        println!("Worded differently, so judge for yourself whether they differ\n");
        unclear.into_iter().for_each(|decision| row(decision, ""));
    }
    if !reading.assumed.is_empty() {
        println!("{}, and not in your prompt\n", if reading.planned { "The same from everyone who raised it" } else { "Shared by most attempts" });
        for item in &reading.assumed {
            let answer = item.answer.replace('\n', " / ");
            println!("{}{}: {answer}  ({} of {})", if item.observed { "$ " } else { "" }, item.question, item.attempts, reading.attempts.len());
        }
    }
    if !reading.raised.is_empty() {
        println!("{}Named by one attempt only\n", if reading.assumed.is_empty() { "" } else { "\n" });
        for item in &reading.raised {
            println!("{}: {}  ({})", item.question, item.answer, item.attempt);
        }
    }
    Ok(())
}

fn row(decision: &Decision, nature: &str) {
    println!("{}{}{nature}", if decision.observed { "$ " } else { "" }, decision.question);
    for (answer, names) in &decision.answers {
        println!("    {:<40} {}", answer.replace('\n', "\n    "), names.join(" "));
    }
    println!();
}

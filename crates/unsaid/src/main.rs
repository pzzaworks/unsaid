//! unsaid: the decisions your prompt left to the agent.

mod agents;
mod facts;
mod init;
mod plan;
mod review;
mod run;
mod split;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use agent_sessions::setup::{self, Moment};
use agent_sessions::{Event, EventKind, Session, hook, parse};
use anyhow::{Context, bail};
use clap::{Args, Parser, Subcommand};

use agents::{AGENTS, Runner};
use review::{Choice, Kind, Review};
use run::{Candidate, Plan};
use split::{Attempt, Decision, Nature, Reading};

#[derive(Parser)]
#[command(version, about = "Shows what coding agents decided for you")]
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
        /// Show every value, not only limits, times, sizes and money.
        #[arg(long)]
        all: bool,
        /// Exit with 1 when the code differs from a decision in `.unsaid`.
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
    /// A start hook: tells the agent what this project settled in `.unsaid`.
    Nudge {
        #[arg(long)]
        agent: String,
    },
    /// Keep decisions in `.unsaid`, so that `review` stays silent until the code differs.
    Settle {
        /// For example `"max attempts = 5"`.
        #[arg(required = true)]
        decisions: Vec<String>,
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
        Command::Review { session, all, check, repo, json, markdown } => {
            let repo = repo.canonicalize()?;
            let Some(review) = newest(&repo, session.as_deref())? else {
                if let Some(id) = session {
                    bail!("no session {id} left a decision in the code of {}", repo.display());
                }
                if json {
                    println!("null");
                }
                eprintln!("no session left a decision in the code of {}", repo.display());
                return Ok(ExitCode::SUCCESS);
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&review)?);
            } else if markdown {
                print!("{}", page(&review, all));
            } else {
                report(&review, all);
            }
            if check && review.choices.iter().any(|choice| choice.settled.is_some()) {
                return Ok(ExitCode::FAILURE);
            }
        }
        command @ (Command::Gate | Command::Nudge { .. }) => {
            let mut payload = String::new();
            std::io::stdin().read_to_string(&mut payload)?;
            // The agent's work goes on whatever happens here.
            match if let Command::Nudge { agent } = &command { nudge(agent, &payload) } else { gate(&payload) } {
                Ok(Some(answer)) => println!("{answer}"),
                Ok(None) => {}
                Err(error) => eprintln!("unsaid: {error:#}"),
            }
        }
        Command::Settle { decisions, repo } => {
            let read = |line: &String| review::entry(line).with_context(|| format!("write `{line}` as `name = value`"));
            let entries = decisions.iter().map(read).collect::<anyhow::Result<Vec<_>>>()?;
            println!("kept in {}", review::settle(&hook::project(&repo.canonicalize()?), entries)?.display());
        }
        Command::Init { project, remove } => {
            let root = init::root(project)?;
            if !project {
                hooks(remove)?;
            }
            if remove {
                init::remove(&root)?;
            } else if !init::install(&root)? {
                return Ok(ExitCode::FAILURE);
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// The review of one session: the newest that wrote code here, or the one asked for.
fn newest(repo: &Path, id: Option<&str>) -> anyhow::Result<Option<Review>> {
    let (given, settled) = (review::instructions(repo), review::settled(&hook::project(repo))?);
    let logs: Vec<PathBuf> = agent_sessions::discover(&[repo]).into_iter().map(|source| source.file).collect();
    let (found, _) = agent_sessions::map_sessions(&[repo], |session| {
        // A subagent hears from another agent, so its log is read with the conversation it worked for.
        if session.sidechain || !id.is_none_or(|id| session.id.starts_with(id)) {
            return None;
        }
        let log = logs.iter().find(|log| log.file_stem().is_some_and(|stem| stem == session.id.as_str()));
        review::review(session, &log.map(|log| helpers(log)).unwrap_or_default(), repo, &given, &settled)
    });
    Ok(found.into_iter().max_by(|a, b| a.at.cmp(&b.at)))
}

/// The subagents that worked for the conversation in `log`. Claude Code keeps their logs in a folder beside it.
fn helpers(log: &Path) -> Vec<Session> {
    let files = std::fs::read_dir(log.with_extension("").join("subagents")).into_iter().flatten().filter_map(Result::ok).map(|entry| entry.path());
    files.filter(|file| file.extension().is_some_and(|extension| extension == "jsonl")).filter_map(|file| parse::claude(&file).ok()).collect()
}

/// Agents whose transcript a stop hook can read.
const GATED: [&str; 2] = ["claude", "codex"];

/// Adds the hooks to the agents on this machine, or takes them out.
fn hooks(remove: bool) -> anyhow::Result<()> {
    if !remove && !setup::HOSTS.iter().any(setup::Host::installed) {
        return Ok(());
    }
    setup::init("unsaid", &[], remove, |host| {
        let mut wishes = vec![(Moment::Start, format!("nudge --agent {}", host.id))];
        wishes.extend(GATED.contains(&host.id).then(|| (Moment::Stop, "gate".into())));
        wishes
    })
}

/// Tells an agent, as its session starts, what the project has settled.
fn nudge(agent: &str, payload: &str) -> anyhow::Result<Option<String>> {
    /// More than this at every start would cost more than it saves.
    const MOST: usize = 40;
    if std::env::var_os("UNSAID_RUN").is_some() {
        return Ok(None);
    }
    let payload: serde_json::Value = serde_json::from_str(payload).context("the hook payload is not JSON")?;
    let folder = payload["cwd"].as_str().or_else(|| payload["workspace_roots"][0].as_str()).unwrap_or(".");
    let settled = review::settled(&hook::project(Path::new(folder)))?;
    // The file comes with the repository, so only short answers get through,
    // not a page of someone's instructions.
    let mut lines: Vec<String> = settled.iter().map(|(question, answer)| format!("- {question} = {answer}")).filter(|line| line.len() <= 100).collect();
    if lines.is_empty() {
        return Ok(None);
    }
    if lines.len() > MOST {
        let more = lines.len() - MOST;
        lines.truncate(MOST);
        lines.push(format!("- and {more} more in `.unsaid`"));
    }
    let text = format!("This project keeps these decisions in `.unsaid`. Hold the code you write to them, and ask the user before you use another answer:\n{}", lines.join("\n"));
    Ok(Some(agent_sessions::reply::reply(agent, &payload, &text)))
}

/// Reads a stop hook's payload. The answer sends the agent back once, to say
/// which choices it made. One it has named is not asked for again.
fn gate(payload: &str) -> anyhow::Result<Option<String>> {
    const MOST: usize = 8;
    let payload: serde_json::Value = serde_json::from_str(payload).context("the hook payload is not JSON")?;
    if payload["stop_hook_active"] == true || std::env::var_os("UNSAID_RUN").is_some() {
        return Ok(None);
    }
    let Some(file) = payload["transcript_path"].as_str().map(PathBuf::from) else { return Ok(None) };
    let codex = file.file_name().is_some_and(|name| name.to_string_lossy().starts_with("rollout-"));
    let mut session = if codex { parse::codex(&file)? } else { parse::claude(&file)? };
    // The last message may not have reached the transcript yet.
    if let Some(last) = payload["last_assistant_message"].as_str() {
        session.events.push(Event { cwd: None, at: None, kind: EventKind::Agent(last.to_owned()) });
    }
    let repo = hook::project(session.cwd.as_deref().unwrap_or(Path::new(".")));
    let Some(review) = review::review(&session, &helpers(&file), &repo, &review::instructions(&repo), &review::settled(&repo)?) else { return Ok(None) };
    // Agents hide errors often, so naming each would be noise. Those are for `review`.
    let telling = |choice: &Choice| matches!(choice.kind, Kind::Value | Kind::Package) && choice.rule && !choice.mentioned;
    let open: Vec<&Choice> = review.choices.iter().filter(|choice| choice.settled.is_some() || telling(choice)).collect();
    if open.is_empty() {
        return Ok(None);
    }
    let mut lines: Vec<String> = open
        .iter()
        .take(MOST)
        .map(|choice| {
            let earlier = choice.settled.as_ref().map(|answer| format!(", but the user decided {answer}")).unwrap_or_default();
            format!("- {choice} in {}:{}{earlier}", choice.file, choice.line)
        })
        .collect();
    if open.len() > MOST {
        // The agent may stand in a subfolder.
        let folder = repo.display().to_string().replace('\'', r"'\''");
        lines.push(format!("- and {} more; `unsaid review --repo '{folder}'` lists them all", open.len() - MOST));
    }
    let reason = format!(
        "You made these choices and the user has not heard about them. Name each one in one short closing message, so the user can change it. Correct only those the user decided otherwise; leave the rest of the code as it is.\n{}",
        lines.join("\n")
    );
    Ok(Some(serde_json::json!({ "decision": "block", "reason": reason }).to_string()))
}

/// The review for the people who read the pull request.
fn page(review: &Review, all: bool) -> String {
    let cell = |text: &str| text.replace('|', "\\|").replace('`', "'");
    let mut out = String::from("### What the agent decided\n\n");
    let shown: Vec<&Choice> = review.choices.iter().filter(|choice| all || choice.rule || choice.settled.is_some()).collect();
    let hidden = review.choices.len() - shown.len();
    if shown.is_empty() && hidden == 0 {
        out.push_str("Nothing that was not asked for.\n");
    } else if !shown.is_empty() {
        out.push_str("Nobody asked for these. Is each one what you want?\n\n| Decision | Where | |\n| --- | --- | --- |\n");
    }
    for choice in shown {
        let note = match &choice.settled {
            Some(answer) => format!("the project settled on `{}`", cell(answer)),
            None if choice.mentioned => "named by the agent".into(),
            None => "not named by the agent".into(),
        };
        out.push_str(&format!("| `{}` | `{}:{}` | {note} |\n", cell(&choice.to_string()), cell(&choice.file), choice.line));
    }
    if hidden > 0 {
        let gap = if out.ends_with("\n\n") { "" } else { "\n" };
        out.push_str(&format!("{gap}{hidden} smaller {} left out; `unsaid review --all` lists them.\n", if hidden == 1 { "choice" } else { "choices" }));
    }
    if !review.tested {
        out.push_str("\nNo test was written.\n");
    }
    out + &format!("\n<sub>From the log of session `{}`, by [Unsaid](https://unsaid.pzza.works)</sub>\n", short(&review.session))
}

/// The start of a session's id, as `--session` takes it. Only a random id is
/// told apart by its start; ids made from the time share theirs.
fn short(id: &str) -> &str {
    let random = id.len() == 36 && id.as_bytes()[14] == b'4' && id.chars().all(|c| c == '-' || c.is_ascii_hexdigit());
    if random { &id[..8] } else { id }
}

fn report(review: &Review, all: bool) {
    let (shown, hidden): (Vec<&Choice>, Vec<&Choice>) = review.choices.iter().partition(|choice| all || choice.rule || choice.settled.is_some());
    println!("{} {}: {} from you, {} from the project, {} decided by the agent\n", review.agent, short(&review.session), review.told, review.read, review.choices.len());
    let part = |title: &str, wanted: &dyn Fn(&Choice) -> bool| {
        let rows: Vec<&&Choice> = shown.iter().filter(|choice| wanted(choice)).collect();
        if rows.is_empty() {
            return;
        }
        println!("{title}");
        for choice in rows {
            let earlier = choice.settled.as_ref().map(|answer| format!("  you decided {answer}")).unwrap_or_default();
            println!("  {:<44} {}:{}{earlier}", choice.to_string(), choice.file, choice.line);
        }
        println!();
    };
    part("Not what you decided", &|choice| choice.settled.is_some());
    part("Decided, and never mentioned to you", &|choice| choice.settled.is_none() && !choice.mentioned);
    part("Decided, and mentioned", &|choice| choice.settled.is_none() && choice.mentioned);
    if !review.tested {
        println!("No test was written");
    }
    if !hidden.is_empty() {
        println!("{} smaller left out, see all with --all", hidden.len());
    }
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
    let repo = repo.canonicalize()?;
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
    let open = run::uncommitted(&repo);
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

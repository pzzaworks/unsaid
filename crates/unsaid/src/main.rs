//! unsaid: the decisions your prompt left to the agent.

mod agents;
mod facts;
mod init;
mod plan;
mod run;
mod split;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, bail};
use clap::{Args, Parser, Subcommand};

use agents::{AGENTS, Runner};
use run::{Candidate, Plan};
use split::{Attempt, Decision, Nature, Reading};

#[derive(Parser)]
#[command(version, about = "Gives one prompt to several coding agents and reads where they disagree")]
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
        #[arg(long, value_delimiter = ',', required = true)]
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
        #[arg(long, value_delimiter = ',', required = true)]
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
    /// Install the skill that tells coding agents when to use `unsaid plan`.
    Init {
        /// Write to this project's folders rather than to your home folder.
        #[arg(long)]
        project: bool,
        /// Delete the skill again.
        #[arg(long)]
        remove: bool,
    },
}

fn main() -> anyhow::Result<ExitCode> {
    agent_sessions::allow_closed_pipe();
    match Cli::parse().command {
        Command::Agents => {
            for agent in AGENTS {
                let state = if agents::installed(agent.command[0]).is_some() { "installed" } else { "-" };
                let proof = if agent.proven { "tested" } else { "" };
                println!("{:<12} {state:<10} {proof:<7} {}", agent.id, agent.command.join(" "));
            }
        }
        Command::Ask { prompt, agents, times, jobs, limit, repo, keep, look } => {
            let (runners, repo) = ready(&agents, times, &repo, false)?;
            let temporary = tempfile::Builder::new().prefix("unsaid-").tempdir()?;
            let work = match &keep {
                Some(dir) => {
                    std::fs::create_dir(dir).with_context(|| format!("{} must be a new folder", dir.display()))?;
                    dir.canonicalize()?
                }
                None => temporary.path().canonicalize()?,
            };
            eprintln!("{} attempts", runners.len() * times);
            let plan = Plan { repo: &repo, prompt: &prompt, runners: &runners, times, jobs, limit: Duration::from_secs(limit * 60), work: &work, apart: false };
            let candidates = run::run(&plan)?;
            if candidates.len() < 2 {
                bail!("fewer than two attempts finished, so there is nothing to compare");
            }
            show(&read(&candidates, &look.probes, &prompt), &look.format)?;
        }
        Command::Plan { prompt, agents, times, jobs, limit, repo, format } => {
            let (runners, repo) = ready(&agents, times, &repo, true)?;
            let temporary = tempfile::Builder::new().prefix("unsaid-").tempdir()?;
            let work = temporary.path().canonicalize()?;
            let asked = plan::instruction(&prompt);
            eprintln!("{} plans", runners.len() * times);
            let plan = Plan { repo: &repo, prompt: &asked, runners: &runners, times, jobs, limit: Duration::from_secs(limit * 60), work: &work, apart: true };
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
                let (name, path) = result.split_once('=').unwrap_or((result, result));
                let dir = Path::new(path).canonicalize().with_context(|| format!("cannot open {path}"))?;
                Ok(Candidate { name: name.into(), agent: name.split('#').next().unwrap_or(name).into(), dir, base: base.clone() })
            };
            let candidates = results.iter().map(candidate).collect::<anyhow::Result<Vec<_>>>()?;
            show(&read(&candidates, &look.probes, &prompt), &look.format)?;
        }
        Command::Init { project, remove } => {
            let root = init::root(project)?;
            if remove {
                init::remove(&root)?;
            } else if !init::install(&root)? {
                return Ok(ExitCode::FAILURE);
            }
        }
    }
    Ok(ExitCode::SUCCESS)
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

/// The agents to start and the repository, once a run can begin.
fn ready(agents: &[String], times: usize, repo: &Path, plan: bool) -> anyhow::Result<(Vec<Runner>, PathBuf)> {
    let repo = repo.canonicalize()?;
    run::outside(&repo)?;
    let runners = agents.iter().map(|spec| Runner::parse(spec, plan)).collect::<anyhow::Result<Vec<_>>>()?;
    for runner in &runners {
        let program = &runner.command[0];
        if !program.contains('/') && agents::installed(program).is_none() {
            bail!("{program} is not installed");
        }
    }
    if runners.len() * times < 2 {
        bail!("one attempt cannot disagree; add an agent or use -n 2");
    }
    Ok((runners, repo))
}

fn read(candidates: &[Candidate], probes: &[String], prompt: &str) -> Reading {
    let attempts: Vec<Attempt> = candidates
        .iter()
        .map(|candidate| Attempt {
            name: candidate.name.clone(),
            agent: candidate.agent.clone(),
            // Read first: a probe may leave files behind.
            facts: facts::facts(&candidate.base, &candidate.dir),
            observed: probes
                .iter()
                .map(|probe| (probe.clone(), run::probe(probe, &candidate.dir, Duration::from_secs(60)).unwrap_or_else(|error| format!("({error})"))))
                .collect(),
        })
        .collect();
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

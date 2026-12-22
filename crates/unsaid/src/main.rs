//! unsaid: the decisions your prompt left to the agent.

mod agents;
mod facts;
mod run;
mod split;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, bail};
use clap::{Args, Parser, Subcommand};

use agents::{AGENTS, Runner};
use run::{Candidate, Plan};
use split::{Attempt, Nature, Reading};

#[derive(Parser)]
#[command(version, about = "Gives one prompt to several coding agents and reads where they disagree")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct Look {
    /// A shell command to run in every result; its output is compared too.
    #[arg(long = "probe")]
    probes: Vec<String>,
    /// Print the open questions as a list to answer and add to the prompt.
    #[arg(long, conflicts_with = "json")]
    brief: bool,
    #[arg(long)]
    json: bool,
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
}

fn main() -> anyhow::Result<ExitCode> {
    agent_sessions::allow_closed_pipe();
    match Cli::parse().command {
        Command::Agents => {
            for agent in AGENTS {
                let state = if agents::installed(agent.command[0]).is_some() { "installed" } else { "-" };
                let proof = if agent.proven { "tested" } else { "documented flags" };
                println!("{:<12} {state:<10} {proof:<17} {}", agent.id, agent.command.join(" "));
            }
        }
        Command::Ask { prompt, agents, times, jobs, limit, repo, keep, look } => {
            let runners = agents.iter().map(|spec| Runner::parse(spec)).collect::<anyhow::Result<Vec<_>>>()?;
            for runner in &runners {
                let program = &runner.command[0];
                if !program.contains('/') && agents::installed(program).is_none() {
                    bail!("{program} is not installed");
                }
            }
            if runners.len() * times < 2 {
                bail!("one attempt cannot disagree; add an agent or use -n 2");
            }
            let repo = repo.canonicalize()?;
            let temporary = tempfile::Builder::new().prefix("unsaid-").tempdir()?;
            let work = match &keep {
                Some(dir) => {
                    std::fs::create_dir(dir).with_context(|| format!("{} must be a new folder", dir.display()))?;
                    dir.canonicalize()?
                }
                None => temporary.path().canonicalize()?,
            };
            eprintln!("{} attempts", runners.len() * times);
            let plan = Plan { repo: &repo, prompt: &prompt, runners: &runners, times, jobs, limit: Duration::from_secs(limit * 60), work: &work };
            let candidates = run::run(&plan)?;
            if candidates.len() < 2 {
                bail!("fewer than two attempts finished, so there is nothing to compare");
            }
            show(&read(&candidates, &look.probes, &prompt), &look)?;
        }
        Command::Compare { base, results, prompt, look } => {
            let base = base.canonicalize().context("the base folder")?;
            let candidate = |result: &String| -> anyhow::Result<Candidate> {
                let (name, path) = result.split_once('=').unwrap_or((result, result));
                let dir = Path::new(path).canonicalize().with_context(|| format!("cannot open {path}"))?;
                Ok(Candidate { name: name.into(), agent: name.split('#').next().unwrap_or(name).into(), dir, base: base.clone() })
            };
            let candidates = results.iter().map(candidate).collect::<anyhow::Result<Vec<_>>>()?;
            show(&read(&candidates, &look.probes, &prompt), &look)?;
        }
    }
    Ok(ExitCode::SUCCESS)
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

fn show(reading: &Reading, look: &Look) -> anyhow::Result<()> {
    if look.json {
        println!("{}", serde_json::to_string_pretty(reading)?);
        return Ok(());
    }
    if look.brief {
        print!("{}", split::brief(reading));
        return Ok(());
    }
    println!("{} attempts part on {} questions\n", reading.attempts.len(), reading.split.len());
    for decision in &reading.split {
        let nature = match decision.nature {
            Nature::CoinFlip => "coin flip",
            Nature::Habit => "agent's habit",
            Nature::Split => "split",
        };
        println!("{}{}  [{nature}]", if decision.observed { "$ " } else { "" }, decision.question);
        for (answer, names) in &decision.answers {
            println!("    {:<40} {}", answer.replace('\n', "\n    "), names.join(" "));
        }
        println!();
    }
    if !reading.assumed.is_empty() {
        println!("Shared by most attempts, and not in your prompt\n");
        for item in &reading.assumed {
            let answer = item.answer.replace('\n', " / ");
            println!("{}{}: {answer}  ({} of {})", if item.observed { "$ " } else { "" }, item.question, item.attempts, reading.attempts.len());
        }
    }
    Ok(())
}

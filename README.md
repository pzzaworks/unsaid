<p align="center">
  <a href="https://unsaid.pzza.works"><img src="https://unsaid.pzza.works/banner.webp" alt="Unsaid - a login lockout prompt, and what it never said: after 5 tries, for 15 minutes" width="100%" /></a>
</p>

<h3 align="center">Find the decisions your prompt left open.</h3>

<p align="center">
  <a href="https://crates.io/crates/unsaid"><img src="https://img.shields.io/crates/v/unsaid.svg" alt="Crates.io" /></a>
  <a href="https://crates.io/crates/unsaid"><img src="https://img.shields.io/crates/d/unsaid.svg" alt="Crates.io downloads" /></a>
  <a href="https://unsaid.pzza.works"><img src="https://img.shields.io/badge/site-unsaid.pzza.works-1e1e1e" alt="Website" /></a>
  <a href="https://unsaid.pzza.works/guide"><img src="https://img.shields.io/badge/docs-guide-1e1e1e" alt="Guide" /></a>
  <img src="https://img.shields.io/badge/rust-1.90%2B-b7410e?logo=rust&logoColor=white" alt="Rust 1.90 or newer" />
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-yellow.svg" alt="License: MIT" /></a>
</p>

Unsaid is a Rust command line tool that shows what a coding agent decided for you. It reads the session you just had and lists the limits, packages and hidden errors you never asked for. Or it gives one prompt to several agents and shows where they differ.

```text
$ unsaid review

Decided, and mentioned
  max retries = 3                              client.mjs:1
  base delay ms = 250                          client.mjs:2

No test was written
```

Real output, shortened. The prompt was "Add retries to getUser in client.mjs for when the request fails", and "reply only: Done". The [stop hook](#for-coding-agents) had the agent name both values anyway.

Across several agents, the same question looks like this:

```text
Shared by most attempts, and not in your prompt

tests: none  (8 of 8)
account, email max attempts, max, max account attempts: 5  (8 of 8)
account window ms, failure window ms, lock ms, lockout ms: 900000 (15 minutes)  (8 of 8)
```

Real output, shortened, from the [login experiment](#results). The prompt asked for a login lockout and said nothing about how many tries or how long. All eight attempts chose 5 tries and 15 minutes.

## Contents

- [Why Unsaid](#why-unsaid)
- [Features](#features)
- [Installation](#installation)
- [Quick start](#quick-start)
- [Commands](#commands)
- [For coding agents](#for-coding-agents)
- [Supported agents](#supported-agents)
- [How it works](#how-it-works)
- [Results](#results)
- [When to use it](#when-to-use-it)
- [Documentation](#documentation)
- [Development](#development)
- [Community and contributing](#community-and-contributing)
- [License](#license)

## Why Unsaid

Run a prompt once and you get one answer, with every open question already settled for you. The next run may settle them another way. `unsaid review` tells you which ones the agent settled, from the session itself, at no extra cost.

Run the prompt several times and the answers show which questions those were. You decide them, add them to the prompt, and the next run is yours.

## Features

- **After the work.** `unsaid review` reads a finished session and separates what you said, what the project already had and what the agent decided alone: limits, times, sizes, new packages, hidden errors and written assumptions. Subagents included.
- **The whole change.** `unsaid review --since main` reads what git says changed, and also lists what no session explains.
- **Without asking.** A stop hook has Claude Code and Codex name those values before they finish.
- **Decide once.** `unsaid settle` keeps your answer in the repository, and code that differs is reported, whoever wrote it.
- **Coin flips.** One agent, asked twice, answers twice. Your next run may land on the other side.
- **Habits.** Each agent is sure of itself, and they differ. You got the taste of whichever one you picked.
- **Shared guesses.** They all agree, and you never said it. The easiest kind to miss.
- **Probes.** A command that runs in every result, so behaviour is compared and not only code.
- **Plans first.** `unsaid plan` asks only for the decisions, so no agent has to write the code.
- **Works in copies.** Each attempt runs in its own copy of your last commit.

## Installation

With Node.js 20 or newer, on macOS or Linux:

```bash
npm install -g unsaid-cli
```

With Homebrew:

```bash
brew install pzzaworks/tap/unsaid
```

Homebrew may ask once whether to trust this formula, since it comes from us and not from Homebrew itself.

Or with Rust 1.90 or newer:

```bash
cargo install unsaid
```

To try it once, `npx unsaid-cli review` is enough.

Unsaid starts the agents you have installed and signed in to. It has no account or server of its own.

The crate is on [crates.io](https://crates.io/crates/unsaid).

## Quick start

In a repository with at least one commit:

```bash
unsaid review                     # what the last session decided for you
unsaid review --since main        # what was decided in the whole branch
unsaid settle "max retries = 5"   # keep your own answer
unsaid review --check             # is the code still what you settled?
unsaid agents                     # the agents it can start
unsaid plan "Add retries to the client" --agents claude,codex
unsaid ask "Add retries to the client" --agents claude,codex -n 3
```

With `ask`, use `-n 2` or more: with a single attempt each, a habit and a coin flip look the same. Then get the open questions as a list to answer and paste under your prompt:

```bash
unsaid ask "Add retries to the client" --agents claude,codex -n 3 --brief
```

> [!WARNING]
> Agents run without stopping for permission. A copy protects your working tree, but it is not a sandbox, so only ask what you would let the agent do unattended.

## Commands

| Command | What it does |
| --- | --- |
| `unsaid review` | Reads a session that already ran and lists what the agent decided and you never said |
| `unsaid settle <decision>...` | Keeps decisions in `.unsaid`, such as `"max retries = 5"` |
| `unsaid ask <prompt>` | Runs the prompt with every agent and compares the results |
| `unsaid plan <prompt>` | Asks every agent only for the decisions it would make, without any code |
| `unsaid compare` | Compares results you already have: folders that started from the same base |
| `unsaid agents` | Lists the agents it can start |
| `unsaid init` | Sets it up for your coding agents: a skill and a start hook for before the work, a stop hook for after it |

Options of `review`:

| Option | Description |
| --- | --- |
| `--session` | A session id, or its start. The newest session that wrote code by default |
| `--since <ref>` | Read everything that changed since this commit or branch, whoever wrote it |
| `--all` | Show every value, not only limits, times, sizes and money |
| `--check` | Hold the whole code to `.unsaid`, whoever wrote it |
| `--json` | Print JSON |
| `--markdown` | Print Markdown, for a pull request |

When work was committed after the session, the review says so: `session of 2026-02-01; 12 commits since then are not covered`. A commit does not count when it mostly holds what the session wrote or installed, or only takes lines away.

### The whole change

`review` alone reads one session. `review --since main` starts from git instead: the commits since then, what is not committed yet, and new files. It lists the limits, packages and hidden errors in them. Those that a session wrote stay where they always are. The rest come under "In the change, and no session explains it": a script, another machine or a person put them there. Code that only moved is not new.

A long list is cut to what matters most, with a little of every file. The last line of it says where the rest is, and `--all` shows everything:

```text
  and 109 more values: 38 in server/lib, 15 in src/terminal, 12 in src-tauri/src, 44 elsewhere
```

### What does not count

Tests, fixtures, text and comments decide nothing. Neither does a file that a tool made: one that says in its first lines that it is generated and not to be edited, a bundle, minified code, a `generated` folder, and `vendor` or `third_party` at the top of the project. `review` names the files it left out for that reason. `.gitattributes` has the last word, as it does on GitHub:

```text
src/schema.ts linguist-generated
src/limits.ts linguist-generated=false
```

### Keep an answer

Write an answer the way you would say it: `"lock window = 15 minutes"` covers a `LOCK_WINDOW_MS` of `900000` too. `2 weeks`, `1.5 hours`, `20%`, `8k` and `10 MB` are understood as well. `at most 5`, `at least 3` and `3-5` leave room. The first amount counts, and what follows ` # ` is a note.

| Line | What it says |
| --- | --- |
| `max retries = 5` | The value under this name, wherever it stands |
| `limit in src/api.ts = 20` | The same, for one file or folder; `in .` is the whole project |
| `package zod = no` | A package you do not want |
| `file .github/workflows = no` | A file or folder you do not want |
| `on error = throw` | No error may be hidden |

A path is read as in `.gitignore`. It has a slash or a dot in it, or, behind `in`, is the name of a file or folder that is there. The line that names the nearest place counts. Any other line, such as `region = eu` or `max retries = not 3`, is told to the agents and not checked, and `settle` says so. Your own comments in `.unsaid` stay as they are. Commit it, and everyone's sessions are held to it.

`unsaid review --check` compares the code as it stands with these lines. It needs no session, so it also works in a release script or on a machine without logs. What git ignores and [what does not count](#what-does-not-count) is left out.

Packages are looked up in `package.json`, `Cargo.toml`, `pyproject.toml`, `requirements.txt`, `Pipfile`, `go.mod`, `Gemfile` and `composer.json`. In a project that has only another list, such as a `pom.xml`, the line is not counted as kept.

| Exit code | Meaning |
| --- | --- |
| `0` | The code keeps what you settled |
| `1` | It says something else somewhere |
| `2` | There was nothing to look at, neither a decision in `.unsaid` nor a session, or something went wrong |

Three things are said and do not fail. A settled name that is nowhere in the code may have been renamed. A name that is there may have a value that cannot be read, as in `#define MAX_RETRIES 3`. And a name of one word, such as `limit` or `timeout ms`, means many things in one project, so it is held only to what a session wrote, until you name a place for it.

### In a pull request

Let the people who review the code see what was decided along the way:

```bash
unsaid review --markdown | gh pr comment --body-file -
```

With `--since main` it covers the whole branch, not only the last session.

With [Byheart](https://github.com/pzzaworks/byheart), the comment also says what the agent wrote from memory:

```bash
{ unsaid review --markdown; byheart audit --markdown; } | gh pr comment --body-file -
```

Options of `ask`:

| Option | Default | Description |
| --- | --- | --- |
| `--agents` | | Agents to run: `claude`, `opencode:some/model` or `name=command {prompt}` |
| `-n`, `--times` | `1` | Attempts per agent |
| `--jobs` | `4` | Attempts that run at the same time |
| `--limit` | `15` | Minutes before an attempt is stopped |
| `--probe` | | A command to run in every result; its output is compared too. Repeatable |
| `--keep` | | Keep the copies and logs in this new folder |
| `--brief` | | Print the open questions as a list to answer |
| `--json` | | Print JSON |

```bash
# compare behaviour as well as code
unsaid ask "Split a bill evenly" --agents claude,opencode -n 3 \
  --probe "node split.mjs 10 3" --probe "node split.mjs 10 0"

# compare results you already have
unsaid compare --base ./before one=./try-1 two=./try-2
```

`plan` takes the same options, except `--probe` and `--keep`, and stops an agent after 5 minutes by default. `init` takes `--project`, to write to the current project, and `--remove`.

## For coding agents

`unsaid plan` is made to run before the work starts. Every agent states the decisions your prompt leaves open, and Unsaid lines them up:

```bash
unsaid plan "Add retries to fetchUser in client.mjs when the request fails" \
  --agents claude,opencode --brief
```

A split or a shared answer is claimed only for questions the agents named alike. Answers in different words are listed side by side for you to judge, and a question that one agent alone raised is listed as that. A plan is what an agent says it would do. What it really does is what `ask` reads.

On one small repository, with Claude Code on Haiku and OpenCode on GLM 5.3 Flash one after the other, three plans of this prompt took 17 to 21 seconds, and one `ask` took 50.

After the work, a stop hook reads what the agent wrote. If it picked a limit, a time or a package that neither you nor the project gave, and did not tell you, it is sent back once to say so. It also hears when the code differs from what you settled, unless you asked for that very value. Once the agent has told you and you wrote again, it is not brought up a second time. Each file is held to the `.unsaid` of the repository it lies in, wherever the agent was started. A repository outside that folder counts only if it keeps decisions, or is another working tree of the same one.

What you settled is not only checked afterwards: every session starts by hearing the decisions in `.unsaid`, so the agent does not have to guess them again. It is asked to keep your new answers with `unsaid settle`. Started in a folder with repositories directly in it, the agent hears which of them keep decisions, and reads the file before it writes there.

Let your agents do both on their own:

```bash
unsaid init                       # for every project
unsaid init --project             # the skill only, for this project
unsaid init --remove
```

The stop hook goes to Claude Code and Codex, if they are installed. The start hook also goes to OpenCode, Gemini, Qwen, Droid, CodeBuddy, Cursor and Copilot. The skill is one short file, written to `.claude/skills/unsaid/SKILL.md`, for Claude Code, and to `.agents/skills/unsaid/SKILL.md`, which Codex, OpenCode, Gemini and Copilot read. The skill tells an agent to run `unsaid plan` when a request leaves something consequential open, and to ask you before it writes code. Unsaid never touches a file it did not write, and an agent inside a run cannot start another one.

## Supported agents

Claude Code, Codex, OpenCode, Gemini, Cursor, Copilot, Pi, Cline, Goose, Antigravity, Qwen, Crush, Kilo, Grok, Amp, Droid, Kiro, CodeBuddy, Kimi, Devin, Vibe, Aider, Auggie, Letta, Qoder, ForgeCode, Rovo Dev and Junie. Anything else that takes a prompt works as `name=command {prompt}`.

Tested end to end with twenty of them, Claude Code, Codex and OpenCode included; `unsaid agents` marks which.

## How it works

1. **Copy.** Each attempt gets its own copy of your last commit, so your working tree stays as it is. What you have not committed is not in it, and Unsaid tells you when that is the case.
2. **Run.** Every agent gets the same prompt, as often as you ask with `-n`, in the folder you are in. An attempt that changed nothing is left out. Whatever an agent started ends with it, and with Ctrl-C.
3. **Read the decisions.** New files and packages, numbers, status codes, what happens on bad input, tests, and what your probes print.
4. **Line them up.** One question at a time: where the attempts part, and what they share that your prompt does not say.

`review` runs no agent. It walks through the session's log and asks of every decision in the code where it came from: your messages and instruction files, something the agent read in the project, or neither. Only what is still in the code is shown.

Your messages are what you typed, also while the agent was working, what you chose when it asked, and what you wrote when you turned a call down. Summaries, reports of helpers and answers of hooks stand in the same place in a log, and are not your word. Instruction files are those of the project, `CLAUDE.md` and `AGENTS.md` in the folders above it up to your home folder, and the global ones of Claude Code, Codex and Gemini. Those outside the project count only where they call a value by its full name: "stop a command after 3 attempts" does not approve `MAX_RETRIES = 3`. Unsaid only reads them.

## Results

Claude Code with Opus 5.6 added a lockout, a password reset and a session cookie to a small login server, eight times each without Unsaid and eight times each with five decisions in `.unsaid`. We started all 48 servers and tried them:

| | Without | With |
| --- | --- | --- |
| Decisions kept | 0 of 40 | 40 of 40 |
| Resets that take a password of one letter | 6 of 8 | 0 of 8 |
| Seconds for a session | 27 | 25 |

The decisions differ from the common values on purpose, because that is when it matters: a strong model picks sensible numbers, just not yours. Full write-up: [House rules](https://unsaid.pzza.works/research/house-rules).

And when nothing is settled, attempts differ. Claude Code with Haiku and OpenCode with GLM 5.3 Flash each got the same login lockout prompt four times. All eight servers worked, and then we attacked them:

| One password tried on many accounts | Attempts |
| --- | --- |
| Never stopped | 3 of 8 |
| Stopped after 20 accounts | 1 of 8 |
| Stopped after 50 accounts | 3 of 8 |
| Stopped after 100 accounts | 1 of 8 |

Both agents were on both sides. All eight also locked an account after 5 wrong passwords for 15 minutes, and none wrote a test, though the prompt says none of this.

These are two prompts and a few attempts each: do not read rates into it, or a ranking of agents. Full write-up: [The part you left out](https://unsaid.pzza.works/research/left-out).

Claude Code with Haiku also got six feature requests in open-source repositories, six times each. Its code held 39 numbers that nobody had asked for:

| Where the agent told you about a number | Numbers |
| --- | --- |
| Named in its closing message | 32 of 39 |
| Only in a code example | 5 of 39 |
| Nowhere | 2 of 39 |

The closing message says most of it, and the stop hook adds what it left out: replayed over these 36 runs, it speaks once, about a default the agent had not mentioned. Full write-up: [It mostly tells you](https://unsaid.pzza.works/research/already-told).

The numbers were nearly the same in every run, but the behaviour was not. Of six body parsers from one prompt, three refused a body that is not JSON, and three dropped a `__proto__` key. Full write-up: [Same numbers, different code](https://unsaid.pzza.works/research/same-numbers).

## When to use it

Use Unsaid before a prompt that matters: one you will reuse, hand to somebody else, or run where a silent default is expensive, such as security, money or data.

`ask` costs a full run for every attempt, so it is too much for a small edit. `plan` costs one short answer per agent. `review` costs nothing, so it fits every session. All of them show which decisions were made, not which one is right. That part stays yours.

## Documentation

- [Guide](https://unsaid.pzza.works/guide): every command, and the settings for each agent
- [House rules](https://unsaid.pzza.works/research/house-rules) and [The part you left out](https://unsaid.pzza.works/research/left-out): the experiments behind the results

## Development

```bash
git clone https://github.com/pzzaworks/unsaid.git
cd unsaid

cargo build
cargo test
cargo clippy --all-targets
```

The prompts and probes are in [`experiments`](https://github.com/pzzaworks/unsaid/tree/main/experiments).

## Community and contributing

Report bugs and ideas in [GitHub Issues](https://github.com/pzzaworks/unsaid/issues). Report security vulnerabilities privately through [GitHub's vulnerability reporting](https://github.com/pzzaworks/unsaid/security/advisories/new), never in public issues.

Pull requests are welcome. Read the [contributing guide](https://github.com/pzzaworks/.github/blob/main/CONTRIBUTING.md) first, and run `cargo test` and `cargo clippy --all-targets` before you open one.

## License

[MIT](LICENSE) © Berke (pzzaworks)

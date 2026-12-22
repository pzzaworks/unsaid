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

Unsaid is a Rust command line tool that gives one prompt to several coding agents and reads where they differ, and what they all assumed without being asked. It starts Claude Code, Codex, OpenCode and 25 more agents, or any command that takes a prompt.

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
- [Supported agents](#supported-agents)
- [How it works](#how-it-works)
- [Results](#results)
- [When to use it](#when-to-use-it)
- [Documentation](#documentation)
- [Development](#development)
- [Community and contributing](#community-and-contributing)
- [License](#license)

## Why Unsaid

Run a prompt once and you get one answer, with every open question already settled for you. The agent rarely mentions that it settled them.

Run it several times and the answers show which questions those were. You decide them, add them to the prompt, and the next run is yours.

## Features

- **Coin flips.** One agent, asked twice, answers twice. Your next run may land on the other side.
- **Habits.** Each agent is sure of itself, and they differ. You got the taste of whichever one you picked.
- **Shared guesses.** They all agree, and you never said it. The easiest kind to miss.
- **Probes.** A command that runs in every result, so behaviour is compared and not only code.
- **Works in copies.** Each attempt runs in its own copy of your last commit.

## Installation

You need Rust 1.90 or newer:

```bash
cargo install unsaid
```

Unsaid starts the agents you have installed and signed in to. It has no account or server of its own.

The crate is on [crates.io](https://crates.io/crates/unsaid).

## Quick start

In a repository with at least one commit:

```bash
unsaid agents                     # the agents it can start
unsaid ask "Add retries to the client" --agents claude,codex -n 3
```

Use `-n 2` or more: with a single attempt each, a habit and a coin flip look the same. Then get the open questions as a list to answer and paste under your prompt:

```bash
unsaid ask "Add retries to the client" --agents claude,codex -n 3 --brief
```

> [!WARNING]
> Agents run without stopping for permission. A copy protects your working tree, but it is not a sandbox, so only ask what you would let the agent do unattended.

## Commands

| Command | What it does |
| --- | --- |
| `unsaid ask <prompt>` | Runs the prompt with every agent and compares the results |
| `unsaid compare` | Compares results you already have: folders that started from the same base |
| `unsaid agents` | Lists the agents it can start |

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

## Supported agents

Claude Code, Codex, OpenCode, Gemini, Cursor, Copilot, Pi, Cline, Goose, Antigravity, Qwen, Crush, Kilo, Grok, Amp, Droid, Kiro, CodeBuddy, Kimi, Devin, Vibe, Aider, Auggie, Letta, Qoder, ForgeCode, Rovo Dev and Junie. Anything else that takes a prompt works as `name=command {prompt}`.

Tested end to end with twenty of them, Claude Code, Codex and OpenCode included; `unsaid agents` marks which.

## How it works

1. **Copy.** Each attempt gets its own copy of your last commit, so your working tree stays as it is.
2. **Run.** Every agent gets the same prompt, as often as you ask with `-n`.
3. **Read the decisions.** New files and packages, numbers, status codes, what happens on bad input, tests, and what your probes print.
4. **Line them up.** One question at a time: where the attempts part, and what they share that your prompt does not say.

## Results

Claude Code with Haiku and OpenCode with GLM 5.3 Flash each got the same login lockout prompt four times. All eight servers worked, and then we attacked them:

| One password tried on many accounts | Attempts |
| --- | --- |
| Never stopped | 3 of 8 |
| Stopped after 20 accounts | 1 of 8 |
| Stopped after 50 accounts | 3 of 8 |
| Stopped after 100 accounts | 1 of 8 |

Both agents were on both sides. All eight also locked an account after 5 wrong passwords for 15 minutes, and none wrote a test, though the prompt says none of this.

These are two prompts and a few attempts each: do not read rates into it, or a ranking of agents. Full write-up: [The part you left out](https://unsaid.pzza.works/research/left-out).

## When to use it

Use Unsaid before a prompt that matters: one you will reuse, hand to somebody else, or run where a silent default is expensive, such as security, money or data.

It costs a full run for every attempt, so it is too much for a small edit. And it shows which decisions were made, not which one is right. That part stays yours.

## Documentation

- [Guide](https://unsaid.pzza.works/guide): every command, and the settings for each agent
- [The part you left out](https://unsaid.pzza.works/research/left-out): the experiment behind the results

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

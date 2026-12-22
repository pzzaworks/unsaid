<p align="center">
  <img src="assets/unsaid.svg" alt="unsaid" width="80" />
</p>

<h1 align="center">unsaid</h1>

<p align="center">
  <strong>Find the decisions your prompt left open.</strong>
</p>

<p align="center">
  unsaid gives one prompt to several coding agents and reads where they differ, and what they all assumed without being asked.
</p>

<p align="center">
  <a href="https://unsaid.pzza.works"><img src="https://img.shields.io/badge/site-unsaid.pzza.works-1e1e1e" alt="Website" /></a>
  <a href="https://unsaid.pzza.works/guide"><img src="https://img.shields.io/badge/docs-guide-1e1e1e" alt="Guide" /></a>
  <img src="https://img.shields.io/badge/rust-1.90%2B-b7410e?logo=rust&logoColor=white" alt="Rust 1.90 or newer" />
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-yellow.svg" alt="License: MIT" /></a>
</p>

Run a prompt once and you get one answer, with every open question already settled for you. Run it several times and the answers show which questions those were.

## Features

- **Coin flips.** One agent, asked twice, answers twice. Your next run may land on the other side.
- **Habits.** Each agent is sure of itself, and they differ. You got the taste of whichever one you picked.
- **Shared guesses.** They all agree, and you never said it. The easiest kind to miss.
- **Probes.** A command that runs in every result, so behaviour is compared and not only code.
- **Works in copies.** Each attempt runs in its own copy of your last commit.

## Installation

From a checkout of this repository, with Rust 1.90 or newer:

```bash
cargo install --path crates/unsaid
```

unsaid starts the agents you have installed and signed in to. It has no account or server of its own.

## Usage

```bash
unsaid ask "Add retries to the client" --agents claude,codex -n 3

# compare behaviour as well as code
unsaid ask "Split a bill evenly" --agents claude,opencode -n 3 \
  --probe "node split.mjs 10 3" --probe "node split.mjs 10 0"

# compare results you already have
unsaid compare --base ./before one=./try-1 two=./try-2

unsaid agents                     # the agents it can start
```

Use `-n 2` or more: with a single attempt each, a habit and a coin flip look the same. Pick a model with `claude:haiku`, set `--limit` to stop slow attempts after some minutes, and add `--brief` for a list to answer and paste under your prompt, or `--json` to use the result elsewhere.

> Agents run without stopping for permission. A copy protects your working tree, but it is not a sandbox, so only ask what you would let the agent do unattended. Every attempt costs you a run.

## Supported agents

Claude Code, Codex, OpenCode, Gemini, Cursor, Copilot, Pi, Cline, Goose, Antigravity, Qwen, Crush, Kilo, Grok, Amp, Droid, Kiro, CodeBuddy, Kimi, Devin, Vibe, Aider, Auggie, Letta, Qoder, ForgeCode, Rovo Dev and Junie. Anything else that takes a prompt works as `name=command {prompt}`.

Run live with Claude Code and OpenCode, and with eighteen others against a scripted model. The remaining eight need an account and follow each tool's documentation; `unsaid agents` marks which is which.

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

## Development

```bash
cargo build
cargo test
cargo clippy --all-targets
```

The prompts and probes are in [`experiments`](experiments).

## License

[MIT](LICENSE)

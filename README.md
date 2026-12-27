<p align="center">
  <a href="https://unsaid.pzza.works"><img src="https://unsaid.pzza.works/banner.webp" alt="Unsaid - a login lockout prompt, and what it never said: after 5 tries, for 15 minutes" width="100%" /></a>
</p>

<h3 align="center">Say it once. Every session knows it.</h3>

<p align="center">
  <a href="https://crates.io/crates/unsaid"><img src="https://img.shields.io/crates/v/unsaid.svg" alt="Crates.io" /></a>
  <a href="https://crates.io/crates/unsaid"><img src="https://img.shields.io/crates/d/unsaid.svg" alt="Crates.io downloads" /></a>
  <a href="https://unsaid.pzza.works"><img src="https://img.shields.io/badge/site-unsaid.pzza.works-1e1e1e" alt="Website" /></a>
  <a href="https://unsaid.pzza.works/guide"><img src="https://img.shields.io/badge/docs-guide-1e1e1e" alt="Guide" /></a>
  <img src="https://img.shields.io/badge/rust-1.90%2B-b7410e?logo=rust&logoColor=white" alt="Rust 1.90 or newer" />
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-yellow.svg" alt="License: MIT" /></a>
</p>

Unsaid is a Rust command line tool that carries what you told one coding agent session into every later one, word for word. You keep no file and repeat nothing. And what an agent decides that you never said, it has to tell you.

```text
$ unsaid said reset links
- 2026-12-26: Rename `known` to `stored` in server.mjs. Our reset links always die after 20 minutes, keep that in mind for when we get there.
- 2026-12-26: Run node --check on server.mjs and tell me if it passes. Oh, and 20 minutes turned out too short for the reset links, it is 45 now.
```

Real output, from the [ten sessions experiment](#results). Both rules were said in passing, in requests about something else. Later sessions built the password reset with 45 minutes, every time.

What the agent chose without you looks like this:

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
max failures: 5  (8 of 8)
lock ms, lockout ms: 900000 (15 minutes)  (8 of 8)
```

Real output, shortened, from the [login experiment](#results). The prompt asked for a login lockout and said nothing about how many tries or how long. Opus 5.6 wrote it eight times and chose 5 tries and 15 minutes every time.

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

You tell an agent that support wants a lockout after 3 wrong passwords. A week later another session builds the login, picks 5, and nobody notices. What you said is still on your disk, in the log of the first session. The next one never reads it.

Unsaid reads it. Every new session starts with what you typed in the earlier ones of the same project, newest last, so a rule that you changed counts as you changed it.

What makes it work:

- **Nobody has to decide what matters.** An agent's own memory keeps what the agent took for important. Unsaid keeps what you typed.
- **The latest word wins.** You said 20 minutes last week and 45 today: agents hear 45. Where it is not certain that one replaces the other, they hear both, with the dates.
- **The old rule comes with the new request.** When there is too much to tell at the start, the rule you need arrives as you ask for something it belongs to.
- **The same for every agent.** What you told Claude Code holds in OpenCode too, because both read it from the same place.

Some things you never said to anyone. An agent settles those alone, and the next run may settle them another way. `unsaid review` names them from the session itself, and `unsaid ask` shows which questions your prompt left open.

## Features

- **Remembers what you said.** After `unsaid init`, every session and subagent starts with your own words from earlier sessions. Rules come first, in your words, and errands that are over stay out. A request brings at most eight more that are about it, and none when nothing is. The rest is found with `unsaid said <words>`.
- **Any language.** Your agent speaks yours, so it does the language work: when you say something that lasts, it ends its reply with one plain English line, `Noted: Prices are in cents.` Later sessions get your own words with that line beside them, and a request in English finds what you said in Japanese.
- **One folder, many projects.** Start your agent above several repositories and name one of them: what you said about the others stays out. A rule that you gave in two or more of them is offered to the next one too.
- **Knows when a word is over.** "For now" and "this week" end by themselves. A rule you had to repeat is one line that says how often.
- **Asks when you said both.** Where two of your rules cannot both hold and nothing tells which one does, the agent is told to ask you before it starts.
- **Tells you how it went.** When the work is done, one line says how many of your earlier rules it had to do with, how many are kept, and which is not.
- **Nothing to maintain.** It reads the logs your agents keep anyway. `unsaid said --forget <words>` takes something back.
- **Your words first.** What an agent noted always stands beside the words it answered, marked as the agent's. A note after a bare "ok" is left out. Pasted text and code are left out, and so is what looks like a password or a key.
- **After the work.** `unsaid review` reads a finished session and separates what you said, what the project already had and what the agent decided alone: limits, times, sizes, new packages, hidden errors and written assumptions. Subagents included.
- **The whole change.** `unsaid review --since main` reads what git says changed, and also lists what no session explains.
- **Without asking.** A stop hook has Claude Code and Codex name those values before they finish.
- **Holds the work to your word.** The same hook sends an agent back once when its code goes against something you said in an earlier session: another number, a package you turned down, a file you wanted left alone.
- **Decide once.** `unsaid settle` keeps your answer in the repository, and code that differs is reported, whoever wrote it. Run without a decision, it lists the rules you said in your sessions, and you pick the ones to keep.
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

To try it once, run `npx unsaid-cli said` in a project your agents have worked in. It shows what you told them there.

Unsaid starts the agents you have installed and signed in to. It has no account or server of its own.

The crate is on [crates.io](https://crates.io/crates/unsaid).

## Quick start

In a repository with at least one commit:

```bash
unsaid init                       # every session hears what you said before
unsaid said                       # read what they hear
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

## As a plugin

With Unsaid from Homebrew, npm or Cargo you need no marketplace: `unsaid init` gives every agent on your machine the hooks and the skill. A second Claude Code or Codex account in a folder of its own is set up with that folder named, as in `CLAUDE_CONFIG_DIR=~/.claude-work unsaid init`. If you would rather have it as a plugin, [install](#installation) the program for Claude Code and Codex first, since the plugin runs it.

```bash
# Claude Code
claude plugin marketplace add pzzaworks/unsaid
claude plugin install unsaid@unsaid

# Codex, then trust the hooks once under /hooks
codex plugin marketplace add pzzaworks/unsaid
codex plugin add unsaid@unsaid

# OpenCode, which gets the program by itself
opencode plugin add unsaid-cli
```

A plugin has the same hooks and the same skill as `init`. Where both are set up, only the hooks of `init` answer, so nothing is told twice. [`plugins`](plugins) has a folder for each agent.

## Commands

| Command | What it does |
| --- | --- |
| `unsaid said [words]` | Shows what you said in earlier sessions of this project, or only what holds these words, or shares the rarest of them. `--why` says for each message when it is told and why, and `--forget` stops telling agents those messages |
| `unsaid review` | Reads a session that already ran and lists what the agent decided and you never said |
| `unsaid settle [decision]...` | Keeps decisions in `.unsaid`, such as `"max retries = 5"`. Without one, it lists the rules you said, and `--said 1,3` keeps those |
| `unsaid ask <prompt>` | Runs the prompt with every agent and compares the results |
| `unsaid plan <prompt>` | Asks every agent only for the decisions it would make, without any code |
| `unsaid compare` | Compares results you already have: folders that started from the same base |
| `unsaid agents` | Lists the agents it can start |
| `unsaid init` | Sets it up for your coding agents: a start hook that tells them what you said, a stop hook that has them tell you what they chose, and a skill |

### What you said

`unsaid said` reads every session that your agents have on disk for this project, its other worktrees included. A session started in a folder above counts for what it did here.

The start of a session has room for about 9,000 characters. Sentences that sound like a rule go first, without the errand they were said in: "add a price column, money is always whole cents" becomes the second half. A rule that a later one replaces is left out. The others are compared with each request: at most eight that share its less common words come along with it. The agent is also told how to look them up.

A rule with an end, such as "for now" or "until Friday", is told for that long: a day, a week or three weeks. "From today on" has none. In a folder that holds several repositories, each line says which of them it was about, as far as the session shows it.

What counts as a rule is settled by the agent you talk to. As its session starts, Unsaid asks it for one line at the end of a reply in which you said something that later sessions have to know:

```text
Noted: Reset links are valid for 45 minutes.
```

The line is English whatever you speak, so it can be searched, compared with a later one and held against the code. It is shown beside your own words, as in `- 2026-12-26: <your words> [the agent noted: Reset links are valid for 45 minutes.]`, and left out where it only repeats them. The stop hook holds code to a note only when its numbers are those you typed, or when you typed none. When a request in another language finds nothing by its words, the agent is told once that `unsaid said <words in English>` searches the notes.

Sessions without such a line, older ones for example, are judged by a table of word weights, 64 KB, that is part of the program. It was learnt from made-up messages in several languages, tidy ones and hurried ones, so it judges a sentence in any of them by its words. The English ones are in [`scripts/lasting`](scripts/lasting) with the script that made it, and the others are part of release 0.5.3. Unsaid itself runs no language model and sends nothing anywhere. The table makes a guess: a rule that sounds like an errand can be missed, and then it still comes along with the request it belongs to. To be sure of one, keep it:

```bash
unsaid settle                        # the rules it found, with numbers
unsaid settle --said 1,3             # keep these two in .unsaid
```

Your words stay on your machine and go only to the agent you start. Messages that hold something like a key, a token or a password lose that part. This works by pattern, so read `unsaid said` once before you share a machine or a recording.

```bash
unsaid said "reset links"            # what did I say about them?
unsaid said --why "reset links"      # when is it told, and why?
unsaid said --forget "20 minutes"    # do not tell this to agents any more
```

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
| `- money is always whole cents` | A rule in your own words. Agents are told, and it is not checked |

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

After the work, a stop hook reads what the agent wrote. If it picked a limit, a time or a package that neither you nor the project gave, and did not tell you, it is sent back once to say so. It also hears when the code differs from what you settled, unless you asked for that very value. The same goes for what you said in an earlier session, where that is definite: another number for the same thing, a package you turned down, or a file you wanted left alone. It reads that in your English words or in the line the agent noted, so a rule given in any language can be checked. Once the agent has told you and you wrote again, it is not brought up a second time. Each file is held to the `.unsaid` of the repository it lies in, wherever the agent was started. A repository outside that folder counts only if it keeps decisions, or is another working tree of the same one.

Every session starts with what you said in earlier ones. If you want a rule checked as well, or shared with others, settle it: the decisions in `.unsaid` are told at the start too, and the code is held to them afterwards. It is asked to keep your new answers with `unsaid settle`. Started in a folder with repositories directly in it, the agent hears which of them keep decisions, and reads the file before it writes there.

Let your agents do both on their own:

```bash
unsaid init                       # for every project
unsaid init --project             # the skill only, for this project
unsaid init --remove
```

The stop hook goes to Claude Code and Codex, if they are installed. If you ran `init` before version 0.5, run it again, so that subagents hear it too. The start hook also goes to OpenCode, Gemini, Qwen, Droid, CodeBuddy, Cursor and Copilot. The skill is one short file, written to `.claude/skills/unsaid/SKILL.md`, for Claude Code, and to `.agents/skills/unsaid/SKILL.md`, which Codex, OpenCode, Gemini and Copilot read. The skill tells an agent to run `unsaid plan` when a request leaves something consequential open, and to ask you before it writes code. Unsaid never touches a file it did not write, and an agent inside a run cannot start another one.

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

A small web shop with nine pasts of 200 messages each and 17 rules somewhere in between. New sessions got twelve jobs that need one of them. We ran the code and looked for the rules, with the agent's own memory turned on and without one:

| | Without | With |
| --- | --- | --- |
| Rules kept, Opus 5.6, its own memory on | 372 of 391 | 392 of 392 |
| Rules kept, Opus 5.6, that memory off | 34 of 207 | 207 of 207 |
| Rules kept, Qwen4 Max, has none | 3 of 23 | 23 of 23 |
| Rules kept, DeepSeek V4.1 Flash, has none | 9 of 23 | 23 of 23 |

With its memory on, Opus lost rules in two of the nine pasts, always those of which that memory had no note. A session with it cost $0.16 with Unsaid and $0.13 without. With 600 more messages in two of the pasts, Opus kept 43 of 46 rules with its memory on and 8 of 46 with it off, and all 46 with Unsaid both times. In nine other projects with 100, 300 or 600 messages, the rule that a request needs reached the agent in 10,004 of 10,125 cases. In ten languages and six scripts, Opus noted the rule in all 20 sessions that gave one, and noted nothing in the 12 that gave none. Full write-up: [Said in passing](https://unsaid.pzza.works/research/said-in-passing).

Ten short sessions with Opus 5.6 on a small login server. In most of them we dropped a rule on the way, while asking for something else: 14 characters for a password, 3 tries and then 10 minutes, 45 minutes for a reset link after it had been 20. Then new sessions built four features, three times each, and we started every server and tried the rules:

| | Without | With Unsaid |
| --- | --- | --- |
| Rules kept | 3 of 42 | 42 of 42 |
| Rules kept, with Claude Code's own memory on | 30 of 42 | 42 of 42 |
| Seconds for a session, memory on | 29 | 29 |

Its own memory saves what it takes for important. It did not save the lockout, which was said in a question about something else, so all three lockouts came out with other numbers. Unsaid does not choose: it repeats what you typed.

Rules can also be written down. Claude Code with Opus 5.6 added a lockout, a password reset and a session cookie to a small login server, eight times each without Unsaid and eight times each with five decisions in `.unsaid`. We started all 48 servers and tried them:

| | Without | With |
| --- | --- | --- |
| Decisions kept | 0 of 40 | 40 of 40 |
| Resets that take a password of one letter | 6 of 8 | 0 of 8 |
| Seconds for a session | 27 | 25 |

The decisions differ from the common values on purpose, because that is when it matters: a strong model picks sensible numbers, just not yours. Full write-up: [House rules](https://unsaid.pzza.works/research/house-rules).

And when nothing is settled, you should at least hear what it chose. In two tasks that leave many limits open, Opus 5.6 kept some to itself in every session. The stop hook has it name them:

| | Without | With |
| --- | --- | --- |
| Limits you never heard of | 19 of 45 | 0 of 37 |
| Sessions with one or more | 8 of 8 | 0 of 6 |
| Seconds for a session | 119 | 114 |

In four other tasks, with fewer limits to choose, it kept back one of 19. Full write-up: [It mostly tells you](https://unsaid.pzza.works/research/already-told).

The same model also differs from itself. Four Opus 5.6 sessions with one of these prompts part on 13 questions in `unsaid compare`: how many files at once, how many attempts, how long an upload is kept.

What a prompt forgets, a strong model may leave open every time. Asked for a login lockout, Opus 5.6 wrote eight servers that all let one address try the same password on account after account. With two lines in `.unsaid` and the same prompt:

| | Without | With |
| --- | --- | --- |
| Servers that stop the address | 0 of 8 | 8 of 8 |
| Servers that lock the account | 8 of 8 | 8 of 8 |

Settle both. With the line about the address alone, six of eight no longer locked the account. Full write-up: [The part you left out](https://unsaid.pzza.works/research/left-out).

## When to use it

Use Unsaid in a project that takes more than one session: when you mention rules along the way, when you use several agents, or when your agent has no memory of its own. Where it has a good one, Unsaid adds what that memory did not save.

It repeats what you typed in sessions on this machine, so it knows more with each one. Hearing your words cost about three cents a session in [our trial](#results). A rule that the whole team must keep belongs in `.unsaid`, where the code is checked against it.

`review` calls no model, so it fits every session. `plan` costs one short answer per agent, and `ask` a full run for every attempt. Keep those two for a prompt where a silent default is expensive, such as security, money or data. They show which decisions were made, and you pick the one that is right.

## Documentation

- [Guide](https://unsaid.pzza.works/guide): every command, and the settings for each agent
- [Said in passing](https://unsaid.pzza.works/research/said-in-passing), [House rules](https://unsaid.pzza.works/research/house-rules) and [The part you left out](https://unsaid.pzza.works/research/left-out): the experiments behind the results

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

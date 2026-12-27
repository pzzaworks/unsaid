# Unsaid for Codex

You say a rule once, in the middle of something else, and later sessions never hear of it. Unsaid tells them, in your own words. After the work it looks for what the agent decided on its own, such as a limit, a timeout or a package, so that you hear of it. The [results](https://unsaid.pzza.works/research) come from measured sessions.

## Install

The plugin runs the `unsaid` program, so install that first. On macOS or Linux:

```bash
brew install pzzaworks/tap/unsaid
```

or, with Node.js 20 or newer, `npm install -g unsaid-cli`. With the program there, `unsaid init` sets up every agent on your machine, and you need no plugin. To have it as a plugin instead:

```bash
codex plugin marketplace add pzzaworks/unsaid
codex plugin add unsaid@unsaid
```

Run `/hooks` in Codex once and trust the hooks.

If you have already run `unsaid init`, the plugin leaves the work to the hooks it made, so nothing runs twice.

## What it runs

- As a session or a subagent starts, `unsaid nudge` tells it what you said in earlier sessions here, and asks the agent to note new rules in one line.
- With your request, it adds what you said about that subject, or stays silent.
- Before the agent stops, `unsaid gate` reads what it wrote. It sends the agent back once when the code goes against something you said, or when it picked a value that you were not told about.
- The skill tells the agent to run `unsaid plan` before it builds something that leaves important choices open. That command starts other coding agents you have installed and asks them which choices they would make.

## What it reads and keeps

It reads the logs of your coding agents and the project you work in. It keeps an index of your messages in `~/.local/share/agent-sessions`, readable only by you, which you can delete at any time. Parts that look like a key, a token or a password are left out. The program itself uses no network and has no telemetry. What it tells goes to the agent you started, and so to the model that agent uses.

The source of the program is on [GitHub](https://github.com/pzzaworks/unsaid). Questions and problems are welcome in its [issues](https://github.com/pzzaworks/unsaid/issues).

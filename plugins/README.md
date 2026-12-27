# Plugins

One folder for each agent that takes plugins:

| Folder | Agent | Install |
| --- | --- | --- |
| [`claude-code`](claude-code) | Claude Code | `claude plugin marketplace add pzzaworks/unsaid`, then `claude plugin install unsaid@unsaid` |
| [`codex`](codex) | Codex | `codex plugin marketplace add pzzaworks/unsaid`, then `codex plugin add unsaid@unsaid` |
| [`opencode`](opencode) | OpenCode | `opencode plugin add unsaid-cli` |

**With Unsaid from Homebrew, npm or Cargo you need none of them.** The program brings the same hooks and the same skill, and one command sets them up:

```bash
unsaid init                      # every agent on this machine
unsaid init --remove             # take it out again
```

That also covers Gemini, Qwen, Droid, CodeBuddy, Cursor and Copilot.

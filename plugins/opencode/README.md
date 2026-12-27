# Unsaid for OpenCode

There are three ways to the same thing. Restart OpenCode after any of them.

- **You have the program**, from Homebrew, npm or Cargo: run `unsaid init`. It sets up OpenCode and your other agents.
- **You have nothing yet:** run `opencode plugin add unsaid-cli`. The npm package is the plugin, and it gets the program by itself.
- **You want it in one project:** copy [`unsaid.js`](unsaid.js) to `.opencode/plugins` there. It runs the `unsaid` that is on your path.

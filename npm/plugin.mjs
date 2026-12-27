// The OpenCode plugin: passes its events on to the program. A release puts
// opencode.mjs beside this file, from crates/sessions/src.
import { plugin } from "./opencode.mjs";
import { find } from "./program.mjs";

let found;

export default plugin({
  id: "unsaid",
  args: {
    SessionStart: ["nudge", "--agent", "opencode"],
    UserPromptSubmit: ["nudge", "--agent", "opencode"],
  },
  env: { UNSAID_PLUGIN: "opencode" },
  // Looked for once, and again only where that failed.
  find: () => (found ??= find({ least: true }).catch((error) => ((found = undefined), Promise.reject(error)))),
});

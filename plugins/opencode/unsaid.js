// The Unsaid plugin for OpenCode. It runs the `unsaid` program that is installed on this machine.
import { spawn } from "node:child_process";

/** Runs a program on one event. Whatever goes wrong, the agent goes on. */
const run = (program, args, env, event, payload) =>
  new Promise((resolve) => {
    const child = spawn(program, args, { stdio: ["pipe", "pipe", "ignore"], timeout: 20000, env: { ...process.env, ...env } });
    let said = "";
    child.stdout.on("data", (part) => (said += part));
    child.on("error", () => resolve(""));
    child.on("close", () => resolve(said.trim()));
    child.stdin.on("error", () => {});
    child.stdin.end(JSON.stringify({ hook_event_name: event, ...payload }));
  });

const textOf = (result) => {
  const { content, output } = result ?? {};
  if (typeof content === "string") return content;
  if (content?.length) return content.map((part) => part.text ?? "").join("\n");
  return typeof output === "string" ? output : JSON.stringify(output ?? "");
};

/** Passes the events of OpenCode on to a program: `args` holds what to run it with on each, `find` gives its path. */
const plugin = ({ id, args, env, find }) => ({
  id,
  async setup(ctx) {
    const ask = async (event, payload) => {
      if (!args[event]) return "";
      const program = await find().catch(() => "");
      return program ? run(program, args[event], env, event, payload) : "";
    };
    const cwd = ctx.location.directory;
    const started = new Map();
    const answers = new Map();
    await ctx.session.hook("context", async (event) => {
      const id = event.sessionID ?? "";
      // OpenCode tells us of a session only with its first request, which may be in its log by then.
      const asked = () => event.messages.filter((message) => message.role === "user" && Array.isArray(message.content)).map(textOf);
      if (!started.has(id)) started.set(id, ask("SessionStart", { session_id: id, cwd, heard: JSON.stringify(asked()) }));
      const text = await started.get(id);
      if (text && !event.system.some((part) => part.text === text)) event.system.push({ type: "text", text });
      if (!args.UserPromptSubmit) return;
      // The model sees every message again at every step, so an answer stays with its request.
      const heard = [text];
      for (const message of event.messages) {
        if (message.role !== "user" || !Array.isArray(message.content)) continue;
        const prompt = textOf(message);
        const key = `${id} ${message.id ?? prompt}`;
        if (!answers.has(key)) answers.set(key, ask("UserPromptSubmit", { session_id: id, cwd, prompt, heard: JSON.stringify(heard) }));
        const said = await answers.get(key);
        if (said && !message.content.some((part) => part.text === said)) message.content.push({ type: "text", text: said });
        heard.push(prompt, said);
      }
    });
    await ctx.tool.hook("execute.after", async (event) => {
      const failed = event.status === "error";
      const before = failed ? (event.error?.message ?? textOf(event.result)) : textOf(event.result);
      const call = { session_id: event.sessionID, cwd, tool_name: event.tool, tool_input: event.input };
      const said = await ask(failed ? "PostToolUseFailure" : "PostToolUse", failed ? { ...call, error: before } : { ...call, tool_response: before });
      if (!said) return;
      if (failed && event.error) event.error = { ...event.error, message: `${before}\n\n${said}` };
      else event.result = { ...event.result, content: [{ type: "text", text: before }, { type: "text", text: said }] };
    });
  },
});

export default plugin({
  id: "unsaid",
  args: {
    SessionStart: ["nudge", "--agent", "opencode"],
    UserPromptSubmit: ["nudge", "--agent", "opencode"],
  },
  env: { UNSAID_PLUGIN: "opencode" },
  find: async () => "unsaid",
});

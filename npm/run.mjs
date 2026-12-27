#!/usr/bin/env node
// Runs the released program for this machine.
import { spawnSync } from "node:child_process";
import { find } from "./program.mjs";

const stop = (message) => {
  console.error(`unsaid: ${message}`);
  process.exit(1);
};

const program = await find().catch((error) => stop(error.message));
const run = spawnSync(program, process.argv.slice(2), { stdio: "inherit" });
if (run.error) stop(run.error.message);
process.exit(run.status ?? 1);

#!/usr/bin/env node
// Runs the released program for this machine. The first run downloads it and
// checks it against the checksum that came with this package.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { gunzipSync } from "node:zlib";

const { version, checksums } = JSON.parse(readFileSync(new URL("./package.json", import.meta.url), "utf8"));
const TOOL = "unsaid";
const TARGETS = {
  "darwin-arm64": "aarch64-apple-darwin",
  "darwin-x64": "x86_64-apple-darwin",
  "linux-arm64": "aarch64-unknown-linux-gnu",
  "linux-x64": "x86_64-unknown-linux-gnu",
};

function stop(message) {
  console.error(`${TOOL}: ${message}`);
  process.exit(1);
}

// One place for every version, so that hooks set up by an older one keep working.
const folder = join(homedir(), `.${TOOL}`, "bin");
const program = join(folder, TOOL);
const stamp = join(folder, "version");

async function download() {
  const target = TARGETS[`${process.platform}-${process.arch}`];
  if (!target) stop(`there is no ready build for ${process.platform} ${process.arch}. Use: cargo install ${TOOL}`);
  const file = `${TOOL}-${target}.gz`;
  const url = `https://github.com/pzzaworks/${TOOL}/releases/download/v${version}/${file}`;
  const answer = await fetch(url).catch((error) => stop(`cannot download ${url}: ${error.cause?.message ?? error.message}`));
  if (!answer.ok) stop(`cannot download ${url}: ${answer.status}`);
  const packed = Buffer.from(await answer.arrayBuffer());
  if (createHash("sha256").update(packed).digest("hex") !== checksums[file]) stop(`${file} is not the file that was released, so it was not run`);
  mkdirSync(folder, { recursive: true });
  const fresh = `${program}.${process.pid}`;
  try {
    writeFileSync(fresh, gunzipSync(packed));
    chmodSync(fresh, 0o755);
    renameSync(fresh, program);
    writeFileSync(stamp, version);
  } finally {
    rmSync(fresh, { force: true });
  }
}

const have = existsSync(program) && existsSync(stamp) ? readFileSync(stamp, "utf8") : "";
if (have !== version) await download();
const run = spawnSync(program, process.argv.slice(2), { stdio: "inherit" });
if (run.error) stop(run.error.message);
process.exit(run.status ?? 1);

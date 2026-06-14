#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";

const repoRoot = resolve(import.meta.dirname, "..");
const outPath = resolve(repoRoot, "runs", "asupersync-runtime-check.json");
const startedAt = new Date().toISOString();
const command = ["cargo", "+nightly", "check", "-q", "--lib", "--features", "asupersync-runtime"];

const result = spawnSync(command[0], command.slice(1), {
  cwd: repoRoot,
  encoding: "utf8",
  env: { ...process.env },
  maxBuffer: 1024 * 1024 * 10,
});

const report = {
  schema: "company_os.asupersync_runtime_compile_check.v1",
  generated_at: new Date().toISOString(),
  started_at: startedAt,
  command: command.join(" "),
  ok: result.status === 0,
  status: result.status,
  signal: result.signal,
  try_trait_v2_available_via: "nightly Rust toolchain",
  feature: "asupersync-runtime",
  dependency: "asupersync 0.3.4",
  stdout_tail: (result.stdout ?? "").slice(-4000),
  stderr_tail: (result.stderr ?? "").slice(-4000),
};

mkdirSync(resolve(repoRoot, "runs"), { recursive: true });
writeFileSync(outPath, `${JSON.stringify(report, null, 2)}\n`);
console.log(outPath);

process.exit(result.status === 0 ? 0 : 1);

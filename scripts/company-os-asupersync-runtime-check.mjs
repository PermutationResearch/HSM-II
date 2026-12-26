#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";

const repoRoot = resolve(import.meta.dirname, "..");
const outPath = resolve(repoRoot, "runs", "asupersync-runtime-check.json");
const startedAt = new Date().toISOString();
const toolchain = process.env.HSM_ASUPERSYNC_RUST_TOOLCHAIN ?? "nightly-2026-07-28";
const command = [
  "cargo",
  `+${toolchain}`,
  "check",
  "-q",
  "--lib",
  "--features",
  "asupersync-runtime",
];

const result = spawnSync(command[0], command.slice(1), {
  cwd: repoRoot,
  timeout: 1_800_000,
  killSignal: "SIGKILL",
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
  rust_toolchain: toolchain,
  nightly_required_by: "asupersync 0.3.9 dependency graph",
  feature: "asupersync-runtime",
  dependency: "asupersync 0.3.9",
  stdout_tail: (result.stdout ?? "").slice(-4000),
  stderr_tail: (result.error?.message ?? result.stderr ?? "").slice(-4000),
};

mkdirSync(resolve(repoRoot, "runs"), { recursive: true });
writeFileSync(outPath, `${JSON.stringify(report, null, 2)}\n`);
console.log(outPath);

process.exit(result.status === 0 ? 0 : 1);

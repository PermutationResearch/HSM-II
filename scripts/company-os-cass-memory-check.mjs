#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";

const repoRoot = resolve(import.meta.dirname, "..");
const outPath = resolve(repoRoot, "runs", "cass-memory-check.json");

const deadline = performance.now() + 120_000;

function run(command, args) {
  const remaining = Math.ceil(deadline - performance.now());
  if (remaining <= 0) {
    return {
      command: [command, ...args].join(" "),
      ok: false,
      status: null,
      stdout: "",
      stderr: "deadline exceeded",
      json: null,
    };
  }
  const result = spawnSync(command, args, {
    cwd: repoRoot,
    timeout: remaining,
    killSignal: "SIGKILL",
    encoding: "utf8",
    maxBuffer: 1024 * 1024 * 5,
  });
  let json = null;
  try {
    json = JSON.parse(result.stdout || "null");
  } catch {
    json = null;
  }
  return {
    command: [command, ...args].join(" "),
    ok: result.status === 0,
    status: result.status,
    stdout: (result.stdout ?? "").slice(-4000),
    stderr: (result.error?.message ?? result.stderr ?? "").slice(-4000),
    json,
  };
}

const cmDoctor = run("cm", ["doctor", "--json"]);
const cmQuickstart = run("cm", ["quickstart", "--json"]);
const cmContext = run("cm", [
  "context",
  "Company OS AgentChat br bd bv cm cass asupersync utility proof",
  "--json",
]);
const cassHealth = run("cass", ["health"]);
const cassStatus = run("cass", ["status", "--robot"]);
const cassCapabilities = run("cass", ["capabilities", "--robot"]);
const cassSearch = run("cass", [
  "search",
  "Company OS AgentChat br bd bv cm cass asupersync",
  "--robot",
  "--limit",
  "5",
]);

const report = {
  schema: "company_os.cass_memory_check.v1",
  generated_at: new Date().toISOString(),
  commands: {
    cm_doctor: cmDoctor,
    cm_quickstart: cmQuickstart,
    cm_context: cmContext,
    cass_health: cassHealth,
    cass_status: cassStatus,
    cass_capabilities: cassCapabilities,
    cass_search: cassSearch,
  },
  ok:
    cmDoctor.ok &&
    cmQuickstart.ok &&
    cmContext.ok &&
    cassHealth.ok &&
    cassStatus.ok &&
    cassCapabilities.ok &&
    cassSearch.ok,
};

mkdirSync(resolve(repoRoot, "runs"), { recursive: true });
writeFileSync(outPath, `${JSON.stringify(report, null, 2)}\n`);
console.log(outPath);

process.exit(report.ok ? 0 : 1);

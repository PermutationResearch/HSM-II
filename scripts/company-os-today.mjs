#!/usr/bin/env node
// Prototype "today" screen for Company OS in Tern: one list of what needs you,
// most urgent first, each row with the one command that acts on it; then what
// agents are running and what to pick up next. It exists to try out the
// content of the cockpit in a terminal tab, where a change takes minutes,
// before it is worth porting to the native block.
//
//   node scripts/company-os-today.mjs
//
// Read-only. The product command is `company-os today`; this prototype adds
// the Beads rows and the stack check for the Tern tab. Company OS reads run one
// at a time to keep each launcher call simple.

import { execFile } from "node:child_process";
import { existsSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const REPO = join(dirname(fileURLToPath(import.meta.url)), "..");
const LAUNCHER = join(REPO, "scripts", "company-os");
const TIMEOUT_MS = 30000;

function run(file, args) {
  return new Promise((resolve) => {
    execFile(file, args, { cwd: REPO, timeout: TIMEOUT_MS, maxBuffer: 16 * 1024 * 1024, env: { ...process.env, NO_COLOR: "1" } }, (error, stdout, stderr) => {
      resolve({ ok: !error, code: error?.code ?? 0, stdout: String(stdout), stderr: String(stderr) });
    });
  });
}

function decode(text) {
  try {
    return JSON.parse(text.trim());
  } catch {
    return undefined;
  }
}

// The operator CLI prints the canonical payload, an error object, or wraps
// the payload in {payload}.
async function companyRead(args) {
  const result = await run("/bin/bash", [LAUNCHER, ...args]);
  const value = decode(result.stdout) ?? decode(result.stderr);
  if (value && typeof value.error === "string") {
    return { error: value.message || value.error, status: value.status };
  }
  if (!result.ok || value === undefined) {
    return { error: (result.stderr.trim().split("\n")[0] || `companyos ${args[0]} exited ${result.code}`).slice(0, 160) };
  }
  return { data: value.payload && typeof value.payload === "object" ? value.payload : value };
}

function brPath() {
  if (process.env.HSM_COMPANY_OS_BR) return process.env.HSM_COMPANY_OS_BR;
  const local = join(homedir(), ".local", "bin", "br");
  return existsSync(local) ? local : "br";
}

async function beadsRead(args) {
  const result = await run(brPath(), [...args, "--json"]);
  const value = decode(result.stdout);
  if (!result.ok || value === undefined) return { error: result.stderr.trim().split("\n")[0] || "br failed" };
  return { data: Array.isArray(value) ? value : Array.isArray(value.issues) ? value.issues : [] };
}

const epoch = (value) => {
  const ms = typeof value === "string" ? Date.parse(value) : NaN;
  return Number.isFinite(ms) ? Math.floor(ms / 1000) : undefined;
};

function age(seconds) {
  if (seconds === undefined) return "";
  if (seconds < 3600) return `${Math.max(1, Math.round(seconds / 60))}m`;
  if (seconds < 86400) return `${Math.round(seconds / 3600)}h`;
  return `${Math.round(seconds / 86400)}d`;
}

const words = (value) => String(value ?? "").replaceAll("_", " ");

// Pure: the inputs gathered below in, the screen's rows out. Rank order is the
// prototype's main hypothesis, so it lives in one place.
export function buildToday(input, now) {
  const needs = [];
  const add = (rank, kind, text, next, at) => needs.push({ rank, kind, text, next, age: at === undefined ? "" : age(now - at) });

  if (!input.health.ok) {
    add(0, "down", input.health.message || "Company OS is not ready", "companyos up");
  }
  if (input.company.loggedOut) {
    add(1, "login", "This computer is not logged in, so approvals, tasks and runs can't be read", "companyos login");
  } else if (input.company.error) {
    add(1, "error", `Company OS reads failed: ${input.company.error}`, "companyos doctor");
  }
  for (const approval of input.company.approvals ?? []) {
    const expires = epoch(approval.expires_at);
    if (expires !== undefined && expires <= now) continue;
    const reason = approval.policy_reason || words(approval.action_type) || "Approval request";
    add(2, "approve", `${reason} (${approval.risk_level ?? "unknown"} risk)`, `companyos approval show ${approval.id}`, epoch(approval.created_at));
  }
  for (const run of input.company.failedRuns ?? []) {
    add(3, "failed", run.summary || `Agent run ${String(run.id).slice(0, 8)}`, `companyos why ${run.id}`, epoch(run.finished_at));
  }
  for (const task of input.company.waitingTasks ?? []) {
    const number = task.display_number !== undefined && task.display_number !== null ? `#${task.display_number} ` : "";
    add(4, "task", `${number}${task.title}`, `companyos task show ${task.id}`, epoch(task.created_at));
  }
  // An epic is a container, not something to act on; its open children carry the work.
  for (const issue of (input.beads.p0 ?? []).filter((item) => item.issue_type !== "epic")) {
    add(5, "P0", `${issue.id} ${issue.title}`, `br show ${issue.id}`);
  }
  for (const issue of input.beads.p1Bugs ?? []) {
    add(6, "P1 bug", `${issue.id} ${issue.title}`, `br show ${issue.id}`);
  }
  needs.sort((a, b) => a.rank - b.rank);

  return {
    needs,
    running: (input.company.runningRuns ?? []).map((run) => ({
      text: run.summary || `Agent run ${String(run.id).slice(0, 8)}`,
      age: age(epoch(run.started_at) === undefined ? undefined : now - epoch(run.started_at)),
      next: `companyos events ${run.id} --follow`,
    })),
    nextUp: (input.beads.ready ?? []).map((issue) => ({ text: `${issue.id} P${issue.priority} ${issue.title}`, next: `br show ${issue.id}` })),
    blocked: input.beads.blocked,
    beadsError: input.beads.error,
  };
}

const clip = (text, width) => (text.length > width ? `${text.slice(0, width - 1)}…` : text);

export function render(today, { health, width = process.stdout.columns || 120 }) {
  const textWidth = Math.max(40, width - 48);
  const lines = [`Company OS · ${health.ok ? `ready · ${health.message}` : "not ready"}`, ""];
  lines.push(today.needs.length === 0 ? "Needs you: nothing." : `Needs you (${today.needs.length})`);
  for (const row of today.needs) {
    lines.push(`  ${row.kind.padEnd(7)} ${clip(row.text, textWidth).padEnd(textWidth)} ${row.age.padStart(4)}  → ${row.next}`);
  }
  lines.push("", today.running.length === 0 ? "Agents running: none." : `Agents running (${today.running.length})`);
  for (const row of today.running) lines.push(`          ${clip(row.text, textWidth).padEnd(textWidth)} ${row.age.padStart(4)}  → ${row.next}`);
  if (today.beadsError) {
    lines.push("", `Beads: ${today.beadsError}`);
  } else {
    lines.push("", `Next up${today.blocked !== undefined ? ` · ${today.blocked} blocked → br blocked` : ""}`);
    for (const row of today.nextUp) lines.push(`          ${clip(row.text, textWidth).padEnd(textWidth)}       → ${row.next}`);
  }
  return lines.join("\n");
}

async function gather() {
  const status = await run("/bin/bash", [LAUNCHER, "status"]);
  const url = status.stdout.match(/https?:\/\/\S+/)?.[0];
  const health = { ok: status.ok && Boolean(url), message: url ?? (status.stderr.trim().split("\n")[0] || status.stdout.trim().split("\n")[0]) };

  // Sequential on purpose (see the header), and the first auth failure stops
  // the rest: they would fail the same way.
  const company = {};
  const reads = [
    ["approvals", ["approvals", "--status", "pending", "--limit", "50"], (data) => data.approvals],
    ["failedRuns", ["ps", "--status", "error", "--limit", "3"], (data) => data.runs],
    ["waitingTasks", ["task", "list", "--state", "waiting_admin", "--limit", "5"], (data) => data.tasks],
    ["runningRuns", ["ps", "--status", "running", "--limit", "5"], (data) => data.runs],
  ];
  if (health.ok) {
    for (const [key, args, pick] of reads) {
      const result = await companyRead(args);
      if (result.error) {
        if (result.status === 401 || /401|not logged in|login/i.test(result.error)) company.loggedOut = true;
        else company.error = result.error;
        break;
      }
      company[key] = pick(result.data) ?? [];
    }
  }

  const beads = {};
  const p0 = await beadsRead(["list", "--status", "open", "--priority", "0"]);
  const p1Bugs = await beadsRead(["list", "--status", "open", "--priority", "1", "--type", "bug"]);
  const blocked = await beadsRead(["blocked"]);
  const ready = await beadsRead(["ready", "--limit", "3"]);
  const beadsError = p0.error || p1Bugs.error || blocked.error || ready.error;
  if (beadsError) beads.error = beadsError;
  else Object.assign(beads, { p0: p0.data, p1Bugs: p1Bugs.data, blocked: blocked.data.length, ready: ready.data });

  return { health, company, beads };
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const input = await gather();
  console.log(render(buildToday(input, Math.floor(Date.now() / 1000)), { health: input.health }));
}

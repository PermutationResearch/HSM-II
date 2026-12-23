#!/usr/bin/env node
// What needs you, for the Tern Today block and its status-line count: one
// list, most urgent first, each row with the one command that acts on it;
// then the urgent backlog, what agents are running and what to pick up next.
//
//   node scripts/company-os-today.mjs          a table
//   node scripts/company-os-today.mjs --json   company_os.tern_today.v1
//
// Read-only. The company rows come ranked from the product command
// `company-os today` (one signed-in read). This script puts the stack and
// login blockers ahead of them and adds what the product command leaves out:
// this checkout's Beads queue, as a separate backlog. `needs` is what the
// status line counts, so it holds only what is waiting on a person now; a
// backlog that is never empty would make that count one to ignore. integrations/tern-companyos/today.luau draws
// the JSON; it opens a row's command only from the row's `open`, which this
// script fills for the reads below and nothing else.

import { execFile } from "node:child_process";
import { existsSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const REPO = join(dirname(fileURLToPath(import.meta.url)), "..");
const LAUNCHER = join(REPO, "scripts", "company-os");
const STATUS_TIMEOUT_MS = 15000;
const COMPANY_TIMEOUT_MS = 30000;
const BEADS_TIMEOUT_MS = 10000;
const NEXT_UP = 3;

function run(file, args, timeout) {
  return new Promise((resolve) => {
    execFile(
      file,
      args,
      {
        cwd: REPO,
        timeout,
        maxBuffer: 16 * 1024 * 1024,
        env: { ...process.env, NO_COLOR: "1", RUST_LOG: "error" },
      },
      (error, stdout, stderr) => {
        resolve({
          ok: !error,
          code: error?.code ?? 0,
          stdout: String(stdout),
          stderr: String(stderr),
        });
      },
    );
  });
}

function decode(text) {
  try {
    return JSON.parse(text.trim());
  } catch {
    return undefined;
  }
}

const firstLine = (text) => text.trim().split("\n")[0];

// The product's reads a row may open, by verb, with the position of the id.
const OPENABLE_READS = new Map([
  ["approval show", 2],
  ["task show", 2],
  ["run events", 2],
  ["why", 1],
]);

// A company row's `next` ("company-os approval show <id>") as the command the
// Today block may open. The text comes from the server, so only the reads
// above pass: another verb, a flag other than --follow (--confirm, say) or a
// character outside ids yields undefined, and the row opens nothing.
export function openRead(next) {
  const tokens = String(next ?? "")
    .trim()
    .split(/\s+/);
  if (tokens.some((token) => !/^[\w.:-]+$/.test(token))) return undefined;
  if (tokens.shift() !== "company-os") return undefined;
  const idAt = OPENABLE_READS.get(`${tokens[0]} ${tokens[1]}`) ?? OPENABLE_READS.get(tokens[0]);
  if (idAt === undefined || tokens[idAt] === undefined || tokens[idAt].startsWith("-"))
    return undefined;
  if (tokens.slice(idAt + 1).some((token) => token !== "--follow")) return undefined;
  return { tool: "company-os", args: tokens };
}

const BEAD_ID = /^[\w.-]+$/;

function beadRow(kind, issue) {
  const id = String(issue.id ?? "");
  const row = { kind, text: `${id} ${issue.title ?? ""}`.trim(), age: "", next: `br show ${id}` };
  if (BEAD_ID.test(id)) row.open = { tool: "br", args: ["show", id] };
  return row;
}

function companyRow(row) {
  const next = typeof row.next === "string" ? row.next : "";
  const open = openRead(next);
  return {
    kind: String(row.kind ?? ""),
    text: firstLine(String(row.text ?? "")),
    age: typeof row.age === "string" ? row.age : "",
    next,
    ...(typeof row.id === "string" ? { id: row.id } : {}),
    ...(open ? { open } : {}),
  };
}

// Pure: what was gathered in, the report out. `needs` is first what stops
// everything else being read (the stack, then the login), then the company's
// own ranking untouched (approvals, failed runs, tasks waiting on an admin).
// `backlog` is P0 Beads, then P1 bugs.
export function buildToday(input) {
  const needs = [];
  const blocker = (kind, text, command) =>
    needs.push({
      kind,
      text,
      age: "",
      next: `company-os ${command}`,
      open: { tool: "company-os", args: [command] },
    });

  if (!input.health.ok) blocker("down", input.health.message || "Company OS is not ready", "up");
  if (input.company.loggedOut) {
    blocker(
      "login",
      "This computer is not logged in, so approvals, tasks and runs can't be read",
      "login",
    );
  } else if (input.company.error) {
    blocker("error", `Company OS reads failed: ${input.company.error}`, "doctor");
  }
  for (const row of input.company.needs ?? []) needs.push(companyRow(row));
  // An epic is a container, not something to act on; its open children carry the work.
  const backlog = [
    ...(input.beads.p0 ?? [])
      .filter((item) => item.issue_type !== "epic")
      .map((issue) => beadRow("P0", issue)),
    ...(input.beads.p1Bugs ?? []).map((issue) => beadRow("P1 bug", issue)),
  ];

  return {
    schema: "company_os.tern_today.v1",
    health: { ok: Boolean(input.health.ok), message: input.health.message ?? "" },
    // Whether the company rows were read, so an empty list is not mistaken for "all clear".
    company: !input.health.ok
      ? "down"
      : input.company.loggedOut
        ? "logged_out"
        : input.company.error
          ? "error"
          : "ready",
    needs,
    backlog,
    running: (input.company.running ?? []).map(companyRow),
    next_up: (input.beads.ready ?? []).map((issue) => beadRow(`P${issue.priority ?? "?"}`, issue)),
    blocked: input.beads.error ? null : (input.beads.blocked ?? 0),
    ...(input.beads.error ? { beads_error: input.beads.error } : {}),
  };
}

const clip = (text, width) => (text.length > width ? `${text.slice(0, width - 1)}…` : text);

export function render(today, width = process.stdout.columns || 120) {
  const textWidth = Math.max(40, width - 52);
  const line = (row) =>
    `  ${row.kind.padEnd(8)} ${clip(row.text, textWidth).padEnd(textWidth)} ${row.age.padStart(4)}  → ${row.next}`;
  const lines = [
    `Company OS · ${today.health.ok ? `ready · ${today.health.message}` : "not ready"}`,
    "",
  ];
  lines.push(
    today.needs.length === 0 ? "Needs you: nothing." : `Needs you (${today.needs.length})`,
    ...today.needs.map(line),
  );
  if (today.company === "ready")
    lines.push(
      "",
      today.running.length === 0
        ? "Agents running: none."
        : `Agents running (${today.running.length})`,
      ...today.running.map(line),
    );
  if (today.backlog.length > 0)
    lines.push("", `Urgent backlog (${today.backlog.length})`, ...today.backlog.map(line));
  if (today.beads_error) lines.push("", `Beads: ${today.beads_error}`);
  else
    lines.push("", `Next up · ${today.blocked} blocked → br blocked`, ...today.next_up.map(line));
  return lines.join("\n");
}

function brPath() {
  if (process.env.HSM_COMPANY_OS_BR) return process.env.HSM_COMPANY_OS_BR;
  const local = join(homedir(), ".local", "bin", "br");
  return existsSync(local) ? local : "br";
}

async function beadsRead(args) {
  const result = await run(brPath(), [...args, "--json"], BEADS_TIMEOUT_MS);
  const value = decode(result.stdout);
  if (!result.ok || value === undefined)
    return { error: firstLine(result.stderr) || `br ${args[0]} failed` };
  // `br ready` prints an array; `br list` and `br blocked` wrap it.
  return { data: Array.isArray(value) ? value : Array.isArray(value.issues) ? value.issues : [] };
}

// `company-os today` prints its report, or an error object, as JSON.
async function companyRead() {
  const result = await run("/bin/bash", [LAUNCHER, "today", "--json"], COMPANY_TIMEOUT_MS);
  const value = decode(result.stdout) ?? decode(result.stderr);
  if (value && typeof value.error === "string") {
    const error = String(value.message || value.error).slice(0, 160);
    return value.status === 401 || /401|not logged in|log in|login/i.test(error)
      ? { loggedOut: true }
      : { error };
  }
  const report = value?.payload && typeof value.payload === "object" ? value.payload : value;
  if (!result.ok || report?.schema !== "company_os.today.v1") {
    const reason =
      firstLine(result.stderr) ||
      (result.ok
        ? "`company-os today` gave a reply this script does not know; the operator CLI may be out of date"
        : `company-os today exited ${result.code}`);
    return /401|not logged in|log in|login/i.test(reason)
      ? { loggedOut: true }
      : { error: reason.slice(0, 160) };
  }
  return {
    needs: Array.isArray(report.needs) ? report.needs : [],
    running: Array.isArray(report.running) ? report.running : [],
  };
}

async function gather() {
  const beadsReads = Promise.all([
    beadsRead(["list", "--status", "open", "--priority", "0"]),
    beadsRead(["list", "--status", "open", "--priority", "1", "--type", "bug"]),
    beadsRead(["blocked"]),
    beadsRead(["ready", "--limit", String(NEXT_UP)]),
  ]);

  const status = await run("/bin/bash", [LAUNCHER, "status"], STATUS_TIMEOUT_MS);
  const url = status.stdout.match(/https?:\/\/\S+/)?.[0];
  // "company-os failed: the workspace is not ready\nlog: …" names the reason.
  const reason = firstLine(status.stderr) || firstLine(status.stdout);
  const health =
    status.ok && url
      ? { ok: true, message: url }
      : {
          ok: false,
          message: reason
            .replace(/^company-os failed:\s*/, "")
            .replace(/^./, (first) => first.toUpperCase()),
        };
  // A down stack fails every company read the same way, so they are skipped.
  const company = health.ok ? await companyRead() : {};

  const [p0, p1Bugs, blocked, ready] = await beadsReads;
  const beadsError = p0.error || p1Bugs.error || blocked.error || ready.error;
  const beads = beadsError
    ? { error: beadsError }
    : { p0: p0.data, p1Bugs: p1Bugs.data, blocked: blocked.data.length, ready: ready.data };
  return { health, company, beads };
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const flags = process.argv.slice(2);
  if (flags.some((flag) => flag !== "--json")) {
    console.error("usage: company-os-today.mjs [--json]");
    process.exitCode = 2;
  } else {
    const today = buildToday(await gather());
    console.log(flags.includes("--json") ? JSON.stringify(today) : render(today));
  }
}

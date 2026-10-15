#!/usr/bin/env node

import { spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import {
  lstatSync,
  mkdirSync,
  readFileSync,
  renameSync,
  rmdirSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { dirname, delimiter, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { issueFromShow, revisionFingerprint } from "./lib/bead-fingerprint.mjs";
import { DependencyDag } from "./lib/dependency-dag.mjs";
import { ensureWorldRepair } from "./lib/world-repair-bead.mjs";

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
// Distinct from wrapper refusals (4) and br's own codes (3 = not found / nothing to do).
const REVISION_CONFLICT_EXIT = 5;
const REAL_BR = process.env.HSM_REAL_BR?.trim() || "br";
const CLEAN_PATH = (process.env.PATH ?? "")
  .split(delimiter)
  .filter((entry) => entry && resolve(entry) !== resolve(SCRIPT_DIR))
  .join(delimiter);

function runBr(args) {
  return spawnSync(REAL_BR, args, {
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
    env: { ...process.env, PATH: CLEAN_PATH },
  });
}

function parseJson(result, label) {
  if (result.status !== 0) {
    throw new Error(`${label} failed: ${(result.stderr || result.stdout || `exit ${result.status}`).trim()}`);
  }
  try {
    return JSON.parse(result.stdout);
  } catch {
    throw new Error(`${label} returned invalid JSON`);
  }
}

function primaryCommand(args) {
  const known = new Set([
    "agents", "audit", "blocked", "capabilities", "changelog", "close", "comments",
    "config", "coordination", "count", "create", "defer", "delete", "dep", "doctor",
    "epic", "gate", "graph", "history", "info", "init", "label", "lint", "list",
    "orphans", "q", "query", "ready", "reopen", "robot-docs", "scheduler", "schema",
    "search", "show", "stale", "stats", "status", "sync", "undefer", "update", "upgrade",
    "version", "where",
  ]);
  const optionsWithValues = new Set(["--db", "--actor", "--lock-timeout"]);
  for (let index = 0; index < args.length; index += 1) {
    const arg = args[index];
    if (optionsWithValues.has(arg)) {
      index += 1;
      continue;
    }
    if (arg.startsWith("-")) continue;
    return known.has(arg) ? index : -1;
  }
  return -1;
}

function isMutation(args, commandIndex) {
  const command = args[commandIndex];
  if (["create", "update", "close", "reopen", "comments", "defer", "undefer", "delete", "label", "audit", "q"].includes(command)) {
    return true;
  }
  if (command === "dep") return ["add", "remove", "rm"].includes(args[commandIndex + 1]);
  if (command === "gate") return args[commandIndex + 1] === "report";
  if (command === "epic") return args[commandIndex + 1] === "close-eligible";
  if (command === "sync") return args.some((arg) => ["--flush-only", "--import-only", "--merge", "--rebuild"].includes(arg));
  if (command === "doctor") return args.includes("--repair") || args.includes("--fix");
  return false;
}

function flagValue(args, flag) {
  const index = args.indexOf(flag);
  return index >= 0 && index + 1 < args.length ? args[index + 1] : null;
}

function rejectImplicitMutationTarget(args, commandIndex) {
  // `br close` (and friends) with no ID falls back to the last-touched issue,
  // which silently mutates an arbitrary bead. Governed mutations must name
  // their target explicitly.
  const command = args[commandIndex];
  if (!["close", "reopen", "delete", "update", "defer", "undefer"].includes(command)) return;
  const optionsWithValues = new Set([
    "--db", "--actor", "--lock-timeout", "--reason", "-r", "--transition-comment",
    "--session", "--agent-name", "--harness", "--model", "--bypass-reason",
  ]);
  for (let index = commandIndex + 1; index < args.length; index += 1) {
    const arg = args[index];
    if (optionsWithValues.has(arg)) {
      index += 1;
      continue;
    }
    if (arg.startsWith("-")) continue;
    return;
  }
  throw new Error(`br ${command} requires an explicit issue ID under governance; the bare form mutates the last-touched issue`);
}

// Optimistic concurrency for a single Bead. `--if-revision <fingerprint>`
// refuses the write unless the target still has the revision fingerprint the
// caller read; `--unconditional` states that the caller knowingly skips the
// guard. Both are wrapper flags and are stripped before br runs.
function takeRevisionGuard(rawArgs) {
  const args = [];
  let expected = null;
  let unconditional = false;
  for (let index = 0; index < rawArgs.length; index += 1) {
    const arg = rawArgs[index];
    if (arg === "--unconditional") {
      unconditional = true;
    } else if (arg === "--if-revision") {
      expected = rawArgs[index + 1] ?? "";
      index += 1;
    } else if (arg.startsWith("--if-revision=")) {
      expected = arg.slice("--if-revision=".length);
    } else {
      args.push(arg);
    }
  }
  if (expected !== null && !/^[0-9a-f]{64}$/.test(expected)) {
    throw new Error("--if-revision requires a lowercase SHA-256 revision fingerprint");
  }
  if (expected !== null && unconditional) {
    throw new Error("--if-revision and --unconditional are mutually exclusive");
  }
  return { args, expected, unconditional };
}

function guardedTarget(args, commandIndex) {
  const command = args[commandIndex];
  const offset = ["update", "close", "reopen", "delete", "defer", "undefer"].includes(command) ? 1
    : ["comments", "label", "dep", "gate"].includes(command) ? 2
    : 0;
  const target = offset ? args[commandIndex + offset] : null;
  if (!target || target.startsWith("-")) {
    throw new Error(
      `--if-revision needs the target Bead immediately after \`br ${command}${offset === 2 ? " <subcommand>" : ""}\``,
    );
  }
  return target;
}

function enforceRevisionGuard(target, expected) {
  const shown = runBr(["show", target, "--json"]);
  let issue = null;
  try {
    issue = issueFromShow(JSON.parse(shown.stdout));
  } catch {
    throw new Error(`br show ${target} returned invalid JSON while checking --if-revision`);
  }
  let actual = null;
  if (shown.status === 0 && issue?.id === target) {
    actual = revisionFingerprint(issue);
  } else if (issue?.error?.code !== "ISSUE_NOT_FOUND") {
    throw new Error(`br show ${target} failed while checking --if-revision: ${(shown.stderr || shown.stdout).trim()}`);
  }
  if (actual === expected) return;
  const conflict = {
    schema: "hsm.br_governed.revision_conflict.v1",
    bead_id: target,
    expected,
    actual,
  };
  const error = new Error(`revision conflict on ${target}: expected ${expected}, found ${actual ?? "missing"}`);
  error.revisionConflict = conflict;
  throw error;
}

function rejectExplicitWorkspaceSelection(args) {
  if (args.some((arg) => (
    arg === "--db"
    || arg.startsWith("--db=")
    || arg === "--no-db"
    || arg === "--allow-stale"
    || arg === "--allow-external-jsonl"
  ))) {
    throw new Error(
      "explicit workspace selection is not supported for governed mutations; select the workspace through the inherited environment",
    );
  }
}

function enforceWorldRepairCloseGates(args, commandIndex) {
  if (args[commandIndex] !== "close") return;
  const values = new Set(["--reason", "-r", "--transition-comment", "--actor", "--lock-timeout", "--session", "--agent-name", "--harness", "--model", "--bypass-reason"]);
  for (let index = commandIndex + 1; index < args.length; index += 1) {
    const target = args[index];
    if (values.has(target)) { index += 1; continue; }
    if (target.startsWith("-")) continue;
    const shown = runBr(["show", target, "--json", "--no-auto-import", "--no-auto-flush"]);
    if (shown.status !== 0) continue; // Preserve ordinary br error handling.
    const issue = issueFromShow(JSON.parse(shown.stdout));
    if (!issue?.labels?.includes("world-repair") || issue.status === "closed") continue;
    const gates = parseJson(runBr(["gate", "list", target, "--robot", "--no-auto-import", "--no-auto-flush"]), "world repair close gate preflight");
    const transition = gates.gated_transitions?.find((row) => row.from === gates.current_status && row.to === "closed");
    const required = ["world_candidate_accepted", "world_regression_verified", "world_dependencies_verified", "world_completion_bound"];
    if (!transition || !Array.isArray(transition.gates) || required.some((name) => !transition.gates.some((gate) => gate.gate === name && gate.satisfied === true))) throw new Error("world repair close refused missing or unsatisfied required policy gates");
  }
}

function rejectClosedBlockingTarget(args, commandIndex) {
  if (args[commandIndex] !== "dep" || args[commandIndex + 1] !== "add") return;
  const type = flagValue(args, "--type") ?? "blocks";
  if (type !== "blocks") return;
  const target = args[commandIndex + 3];
  if (!target || target.startsWith("-")) throw new Error("dependency add requires an explicit target Bead");
  const shown = parseJson(
    runBr(["show", target, "--json", "--no-auto-import", "--no-auto-flush"]),
    `br show ${target}`,
  );
  const issue = Array.isArray(shown) ? shown[0] : shown?.issue ?? shown;
  if (!issue?.id) throw new Error(`dependency target ${target} does not exist`);
  if (issue.status === "closed" || issue.status === "tombstone") {
    throw new Error(`refused closed blocking target ${target}; use a non-blocking relation for historical context`);
  }
}

function refreshDependencySnapshot(args, commandIndex) {
  if (args[commandIndex] !== "dep" || args[commandIndex + 1] !== "add") return;
  const type = flagValue(args, "--type") ?? "blocks";
  if (!["blocks", "parent-child"].includes(type)) return;
  const status = parseJson(
    runBr(["sync", "--status", "--json", "--no-auto-import", "--no-auto-flush"]),
    "br sync --status",
  );
  if (status.dirty_count !== 0 || status.db_newer || status.jsonl_newer || status.workspace_health !== "healthy") {
    throw new Error(
      "dependency snapshot is divergent; run governed repair before adding dependency edges",
    );
  }
}

function rejectDependencyCycle(args, commandIndex) {
  if (args[commandIndex] !== "dep" || args[commandIndex + 1] !== "add") return;
  const type = flagValue(args, "--type") ?? "blocks";
  if (!["blocks", "parent-child"].includes(type)) return;
  const source = args[commandIndex + 2];
  const target = args[commandIndex + 3];
  if (!source || source.startsWith("-") || !target || target.startsWith("-")) return;

  const issues = readIssues(workspacePaths().jsonlPath);
  const edges = issues.flatMap((issue) => (issue.dependencies ?? []).map((dependency) => ({
    from: dependency.issue_id,
    to: dependency.depends_on_id,
    type: dependency.type,
  })));
  const dag = new DependencyDag({ nodes: issues, edges });
  if (dag.wouldCreateCycle(source, target, type)) {
    throw new Error(`refused ${source} -> ${target}: would create dependency cycle`);
  }
}

function workspacePaths() {
  const where = parseJson(
    runBr(["where", "--json", "--no-auto-import", "--no-auto-flush"]),
    "br where",
  );
  if (!where?.jsonl_path || !where?.path) throw new Error("br where did not return workspace paths");
  return {
    beadsDir: where.path,
    jsonlPath: where.jsonl_path,
    anchorPath: resolve(where.path, "beads.base.jsonl"),
  };
}

function acquireGovernedMutationLock() {
  const lockPath = resolve(workspacePaths().beadsDir, "br-governed.lock");
  const ownerPath = resolve(lockPath, "owner.json");
  const token = randomUUID();
  try {
    mkdirSync(lockPath, { mode: 0o700 });
  } catch (error) {
    if (error?.code !== "EEXIST") throw error;
    const metadata = lstatSync(lockPath);
    if (metadata.isSymbolicLink() || !metadata.isDirectory()) {
      throw new Error(`refusing unsafe governed mutation lock ${lockPath}`);
    }
    let owner = "unknown owner";
    try {
      const parsed = JSON.parse(readFileSync(ownerPath, "utf8"));
      if (Number.isSafeInteger(parsed.pid) && parsed.pid > 0) owner = `pid ${parsed.pid}`;
    } catch {
      owner = "incomplete owner record";
    }
    throw new Error(
      `another governed mutation owns ${lockPath} (${owner}); verify the owner is gone and move the lock aside manually`,
    );
  }
  try {
    writeFileSync(ownerPath, `${JSON.stringify({ pid: process.pid, token })}\n`, {
      encoding: "utf8",
      flag: "wx",
      mode: 0o600,
    });
  } catch (error) {
    throw new Error(
      `governed mutation lock initialization failed closed at ${lockPath}; manual recovery required: ${error.message}`,
    );
  }
  return () => {
    const owner = JSON.parse(readFileSync(ownerPath, "utf8"));
    if (owner.pid !== process.pid || owner.token !== token) {
      throw new Error(`governed mutation lock ownership changed at ${lockPath}; refusing cleanup`);
    }
    unlinkSync(ownerPath);
    rmdirSync(lockPath);
  };
}

function readIssues(jsonlPath) {
  return readFileSync(jsonlPath, "utf8")
    .split(/\r?\n/)
    .filter(Boolean)
    .map((line) => JSON.parse(line));
}

function countSatisfiedBlockers(paths) {
  const issues = readIssues(paths.jsonlPath);
  const byId = new Map(issues.map((issue) => [issue.id, issue]));
  let satisfied = 0;
  for (const issue of issues) {
    if (["closed", "tombstone"].includes(issue.status)) continue;
    for (const dependency of issue.dependencies ?? []) {
      if (dependency.type !== "blocks") continue;
      const target = byId.get(dependency.depends_on_id);
      if (target && ["closed", "tombstone"].includes(target.status)) satisfied += 1;
    }
  }
  return satisfied;
}

function refreshAnchor(paths) {
  const flushed = runBr(["sync", "--flush-only", "--json"]);
  if (flushed.status !== 0) throw new Error(`br sync --flush-only failed: ${(flushed.stderr || flushed.stdout).trim()}`);
  const status = parseJson(runBr(["sync", "--status", "--json"]), "br sync --status");
  if (status.dirty_count !== 0 || status.db_newer || status.jsonl_newer) {
    throw new Error("refused merge-anchor update because the Beads database and JSONL are divergent");
  }
  const contents = readFileSync(paths.jsonlPath);
  const temporary = `${paths.anchorPath}.tmp-${process.pid}`;
  writeFileSync(temporary, contents, { mode: 0o600 });
  renameSync(temporary, paths.anchorPath);
}

function maintainLedger() {
  const paths = workspacePaths();
  refreshAnchor(paths);
  return {
    preserved_satisfied_blockers: countSatisfiedBlockers(paths),
    anchor_updated: true,
  };
}

function fail(error) {
  if (error?.revisionConflict) {
    process.stderr.write(`${JSON.stringify(error.revisionConflict)}\n`);
    process.stderr.write(`br-governed: ${error.message}\n`);
    process.exit(REVISION_CONFLICT_EXIT);
  }
  process.stderr.write(`br-governed: ${error instanceof Error ? error.message : String(error)}\n`);
  process.exit(4);
}

let args = process.argv.slice(2);
let releaseMutationLock = () => {};
try {
  const guard = takeRevisionGuard(args);
  args = guard.args;
  if (args[0] === "ensure-world-repair") {
    rejectExplicitWorkspaceSelection(args);
    if (guard.expected !== null || guard.unconditional || args.length !== 3 || args[1] !== "--payload") throw new Error("usage: ensure-world-repair --payload <immutable JSON>");
    const payload = JSON.parse(args[2]);
    releaseMutationLock = acquireGovernedMutationLock();
    const result = ensureWorldRepair(payload, runBr, (dependencyArgs) => {
      refreshDependencySnapshot(dependencyArgs, 0);
      rejectClosedBlockingTarget(dependencyArgs, 0);
      rejectDependencyCycle(dependencyArgs, 0);
    });
    maintainLedger();
    releaseMutationLock();
    releaseMutationLock = () => {};
    process.stdout.write(`${JSON.stringify(result)}\n`);
    process.exit(0);
  }
  if (args[0] === "repair") {
    if (guard.expected !== null || guard.unconditional) {
      throw new Error("--if-revision and --unconditional apply only to governed mutations");
    }
    releaseMutationLock = acquireGovernedMutationLock();
    const result = maintainLedger();
    releaseMutationLock();
    releaseMutationLock = () => {};
    process.stdout.write(`${JSON.stringify({ schema: "hsm.br_governed.repair.v1", ...result })}\n`);
    process.exit(0);
  }

  const commandIndex = primaryCommand(args);
  if (commandIndex < 0) throw new Error("a supported br command is required");
  const mutation = isMutation(args, commandIndex);
  if ((guard.expected !== null || guard.unconditional) && !mutation) {
    throw new Error("--if-revision and --unconditional apply only to governed mutations");
  }
  const guardTarget = guard.expected !== null ? guardedTarget(args, commandIndex) : null;
  if (mutation) {
    rejectImplicitMutationTarget(args, commandIndex);
    rejectExplicitWorkspaceSelection(args);
    releaseMutationLock = acquireGovernedMutationLock();
  }
  // Checked under the governed lock so no other governed mutation can land
  // between this read and the write below.
  if (guardTarget) enforceRevisionGuard(guardTarget, guard.expected);
  enforceWorldRepairCloseGates(args, commandIndex);
  refreshDependencySnapshot(args, commandIndex);
  rejectClosedBlockingTarget(args, commandIndex);
  rejectDependencyCycle(args, commandIndex);

  const result = runBr(args);
  if (result.status !== 0) {
    releaseMutationLock();
    releaseMutationLock = () => {};
    process.stdout.write(result.stdout ?? "");
    process.stderr.write(result.stderr ?? "");
    process.exit(result.status ?? 1);
  }

  if (mutation) maintainLedger();
  releaseMutationLock();
  releaseMutationLock = () => {};
  process.stdout.write(result.stdout ?? "");
  process.stderr.write(result.stderr ?? "");
  process.exit(0);
} catch (error) {
  releaseMutationLock();
  fail(error);
}

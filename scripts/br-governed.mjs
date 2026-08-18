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

import { DependencyDag } from "./lib/dependency-dag.mjs";

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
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
  process.stderr.write(`br-governed: ${error instanceof Error ? error.message : String(error)}\n`);
  process.exit(4);
}

const args = process.argv.slice(2);
let releaseMutationLock = () => {};
try {
  if (args[0] === "repair") {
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
  if (mutation) {
    rejectImplicitMutationTarget(args, commandIndex);
    rejectExplicitWorkspaceSelection(args);
    releaseMutationLock = acquireGovernedMutationLock();
  }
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

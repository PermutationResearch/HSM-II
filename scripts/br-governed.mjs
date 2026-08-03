#!/usr/bin/env node

import { spawnSync } from "node:child_process";
import { readFileSync, renameSync, writeFileSync } from "node:fs";
import { dirname, delimiter, resolve } from "node:path";
import { fileURLToPath } from "node:url";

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

function rejectClosedBlockingTarget(args, commandIndex) {
  if (args[commandIndex] !== "dep" || args[commandIndex + 1] !== "add") return;
  const type = flagValue(args, "--type") ?? "blocks";
  if (type !== "blocks") return;
  const target = args[commandIndex + 3];
  if (!target || target.startsWith("-")) throw new Error("dependency add requires an explicit target Bead");
  const shown = parseJson(runBr(["show", target, "--json"]), `br show ${target}`);
  const issue = Array.isArray(shown) ? shown[0] : shown?.issue ?? shown;
  if (!issue?.id) throw new Error(`dependency target ${target} does not exist`);
  if (issue.status === "closed" || issue.status === "tombstone") {
    throw new Error(`refused closed blocking target ${target}; use a non-blocking relation for historical context`);
  }
}

function workspacePaths() {
  const where = parseJson(runBr(["where", "--json"]), "br where");
  if (!where?.jsonl_path || !where?.path) throw new Error("br where did not return workspace paths");
  return {
    beadsDir: where.path,
    jsonlPath: where.jsonl_path,
    anchorPath: resolve(where.path, "beads.base.jsonl"),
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
try {
  if (args[0] === "repair") {
    const result = maintainLedger();
    process.stdout.write(`${JSON.stringify({ schema: "hsm.br_governed.repair.v1", ...result })}\n`);
    process.exit(0);
  }

  const commandIndex = primaryCommand(args);
  if (commandIndex < 0) throw new Error("a supported br command is required");
  rejectClosedBlockingTarget(args, commandIndex);

  const result = runBr(args);
  if (result.status !== 0) {
    process.stdout.write(result.stdout ?? "");
    process.stderr.write(result.stderr ?? "");
    process.exit(result.status ?? 1);
  }

  if (isMutation(args, commandIndex)) maintainLedger();
  process.stdout.write(result.stdout ?? "");
  process.stderr.write(result.stderr ?? "");
  process.exit(0);
} catch (error) {
  fail(error);
}

#!/usr/bin/env node

import { spawn, spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { constants } from "node:os";
import { dirname, relative, resolve, sep } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";

const repositoryRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
// The override exists so tests can stand in a fixture for Cargo.
const cargoWrapper = process.env.HSM_RUST_COMPLEXITY_CARGO_WRAPPER
  || resolve(repositoryRoot, "scripts/cargo-reliable.sh");
const arguments_ = process.argv.slice(2);
const dryRun = arguments_.includes("--dry-run");
const totalBudgetMilliseconds = integerFromEnvironment("HSM_RUST_COMPLEXITY_BUDGET_MS", 30_000);
// Repository rule: Rust builds start only with at least 4 GiB free on `/`.
const minimumFreeKibibytes = integerFromEnvironment("HSM_RUST_COMPLEXITY_MIN_FREE_KIB", 4 * 1024 * 1024);
// Repository rule: one Rust build at a time. Every rustc job, including one
// behind sccache or clippy-driver, shows `rustc --crate-name` in its command.
const busyBuildPattern = new RegExp(process.env.HSM_RUST_COMPLEXITY_BUSY_PATTERN || String.raw`rustc\s+--crate-name`, "u");
const stopGraceMilliseconds = 5_000;
const excludedPrefixes = [".claude/", "external/", "target/", "third_party/", "tools/"];

function integerFromEnvironment(name, fallback) {
  const value = process.env[name];
  return value && /^\d+$/u.test(value) ? Number(value) : fallback;
}

function stagedPaths() {
  const result = spawnSync(
    "git",
    ["diff", "--cached", "--name-only", "--diff-filter=ACMR", "-z", "--", "*.rs"],
    { cwd: repositoryRoot, encoding: "utf8" },
  );

  if (result.error || result.status !== 0) {
    const detail = result.error?.message ?? (result.stderr.trim() || "git diff failed");
    console.warn(`[rust complexity signal] Could not inspect staged files: ${detail}`);
    return [];
  }

  return result.stdout.split("\0").filter(Boolean);
}

function requestedPaths() {
  const filesIndex = arguments_.indexOf("--files");
  return filesIndex === -1
    ? stagedPaths()
    : arguments_.slice(filesIndex + 1).filter((argument) => !argument.startsWith("--"));
}

function repositoryRelativePath(path) {
  const absolutePath = resolve(repositoryRoot, path);
  return relative(repositoryRoot, absolutePath).split(sep).join("/");
}

function nearestManifest(path) {
  let directory = dirname(resolve(repositoryRoot, path));
  while (directory === repositoryRoot || directory.startsWith(`${repositoryRoot}${sep}`)) {
    const manifest = resolve(directory, "Cargo.toml");
    if (existsSync(manifest)) return manifest;
    if (directory === repositoryRoot) break;
    directory = dirname(directory);
  }
  return null;
}

const manifestTargetsCache = new Map();

// Reads the `[package]` name and every `[[bin]]`, `[[test]]`, `[[example]]`,
// and `[[bench]]` table from a manifest, keyed by the target's `path`. Cargo
// target names need not match the file stem (the root manifest declares
// `hsm-longmemeval` for `src/bin/hsm_longmemeval.rs`), so the stem is only a
// fallback for files no table claims. Only the `key = "string"` lines these
// manifests use are understood; anything else is ignored.
function manifestTargets(manifest) {
  const cached = manifestTargetsCache.get(manifest);
  if (cached) return cached;

  const targets = { packageName: null, byPath: new Map() };
  let section = null;
  let entry = null;
  const finishEntry = () => {
    if (entry?.name && entry.path) targets.byPath.set(entry.path, { kind: entry.kind, name: entry.name });
    entry = null;
  };

  for (const rawLine of readFileSync(manifest, "utf8").split(/\r?\n/u)) {
    const line = rawLine.replace(/^([^"#]*("[^"]*"[^"#]*)*)#.*$/u, "$1").trim();
    if (!line) continue;
    const arrayTable = /^\[\[\s*(bin|test|example|bench)\s*\]\]$/u.exec(line);
    if (arrayTable) {
      finishEntry();
      section = arrayTable[1];
      entry = { kind: section };
      continue;
    }
    if (/^\[.*\]$/u.test(line)) {
      finishEntry();
      section = line === "[package]" ? "package" : null;
      continue;
    }
    const pair = /^([A-Za-z0-9_-]+)\s*=\s*"([^"]*)"\s*$/u.exec(line);
    if (!pair) continue;
    if (section === "package" && pair[1] === "name") targets.packageName = pair[2];
    if (entry && (pair[1] === "name" || pair[1] === "path")) entry[pair[1]] = pair[2];
  }
  finishEntry();
  manifestTargetsCache.set(manifest, targets);
  return targets;
}

function targetSelector(path, manifest) {
  const packageRoot = dirname(manifest);
  const packagePath = relative(packageRoot, resolve(repositoryRoot, path)).split(sep).join("/");
  const segments = packagePath.split("/");
  const targets = manifestTargets(manifest);

  const declared = targets.byPath.get(packagePath);
  if (declared) return [`--${declared.kind}`, declared.name];
  if (packagePath === "src/main.rs" && targets.packageName) {
    return ["--bin", targets.packageName];
  }
  if (segments[0] === "src" && segments[1] === "bin" && segments[2]) {
    return ["--bin", segments[2].replace(/\.rs$/u, "")];
  }
  if (segments[0] === "tests" && segments[1]) {
    return ["--test", segments[1].replace(/\.rs$/u, "")];
  }
  if (segments[0] === "examples" && segments[1]) {
    return ["--example", segments[1].replace(/\.rs$/u, "")];
  }
  if (existsSync(resolve(packageRoot, "src/lib.rs"))) return ["--lib"];
  return [];
}

function shellDisplay(commandArguments) {
  return commandArguments
    .map((argument) => /^[A-Za-z0-9_./:=@+-]+$/u.test(argument) ? argument : JSON.stringify(argument))
    .join(" ");
}

const files = [
  ...new Set(
    requestedPaths()
      .map(repositoryRelativePath)
      .filter((path) => path.endsWith(".rs"))
      .filter((path) => !path.startsWith("../") && !excludedPrefixes.some((prefix) => path.startsWith(prefix)))
      .filter((path) => existsSync(resolve(repositoryRoot, path))),
  ),
];

const scopes = new Map();
for (const path of files) {
  const manifest = nearestManifest(path);
  if (!manifest) continue;
  const selector = targetSelector(path, manifest);
  const key = `${manifest}\0${selector.join("\0")}`;
  const current = scopes.get(key) ?? { manifest, selector, files: [] };
  current.files.push(path);
  scopes.set(key, current);
}

if (scopes.size === 0) process.exit(0);

console.warn(`
[rust complexity signal] Inspecting ${files.length} staged Rust source file${files.length === 1 ? "" : "s"} across ${scopes.size} Cargo target scope${scopes.size === 1 ? "" : "s"}.
[rust complexity signal] These Clippy findings are rough review heuristics, not objective complexity scores.
[rust complexity signal] Look for mixed responsibilities, deep nesting, state-machine or policy branches,
[rust complexity signal] error/authority paths, and long functions whose concepts deserve names.
[rust complexity signal] The warning covers the affected target, so verify that a finding intersects your change.
[rust complexity signal] Do not flatten useful matches or extract helpers merely to lower a number.
`);

if (!existsSync(cargoWrapper)) {
  console.warn("[rust complexity signal] Repository Cargo wrapper is missing; advisory scan skipped.");
  process.exit(0);
}

// A worktree's own target/ is cold, so Clippy there rebuilds every dependency.
// Share the main checkout's target unless the caller chose one.
function cargoTargetDirectory() {
  if (process.env.HSM_CARGO_TARGET_DIR) return process.env.HSM_CARGO_TARGET_DIR;
  const result = spawnSync("git", ["rev-parse", "--path-format=absolute", "--git-common-dir"], {
    cwd: repositoryRoot,
    encoding: "utf8",
  });
  const commonDirectory = result.status === 0 ? result.stdout.trim() : "";
  const mainCheckout = commonDirectory.endsWith(`${sep}.git`) ? dirname(commonDirectory) : repositoryRoot;
  return resolve(mainCheckout, "target");
}

function nearestExistingDirectory(path) {
  let directory = path;
  while (!existsSync(directory) && dirname(directory) !== directory) directory = dirname(directory);
  return directory;
}

function freeKibibytes(targetDirectory) {
  const result = spawnSync("df", ["-Pk", "/", nearestExistingDirectory(targetDirectory)], { encoding: "utf8" });
  if (result.status !== 0) return null;
  const available = result.stdout.trim().split("\n").slice(1).map((line) => Number(line.trim().split(/\s+/u)[3]));
  return available.length > 0 && available.every(Number.isFinite) ? Math.min(...available) : null;
}

function runningRustBuild() {
  const result = spawnSync("ps", ["-axo", "pid=,command="], { encoding: "utf8" });
  if (result.status !== 0) return "process list unavailable";
  return result.stdout.split("\n").find((line) => busyBuildPattern.test(line))?.trim() ?? null;
}

function buildGateRefusal(targetDirectory) {
  const busy = runningRustBuild();
  if (busy) return `another Rust build is running (${busy.slice(0, 160)})`;
  const free = freeKibibytes(targetDirectory);
  if (free === null) return "free disk space could not be measured";
  if (free < minimumFreeKibibytes) {
    return `${(free / 1024 / 1024).toFixed(1)} GiB free is below the ${(minimumFreeKibibytes / 1024 / 1024).toFixed(1)} GiB build floor`;
  }
  return null;
}

function processGroupAlive(groupId) {
  try {
    process.kill(-groupId, 0);
    return true;
  } catch (error) {
    return error.code === "EPERM";
  }
}

function signalProcessGroup(groupId, signal) {
  try {
    process.kill(-groupId, signal);
  } catch {
    // The group is already gone.
  }
}

// `cargo clippy` execs cargo-clippy, which starts `cargo check` as a child, and
// that starts rustc. Signalling only the spawned pid orphans the rest, so the
// scan runs in its own process group and every stop path ends the whole group.
async function stopProcessGroup(groupId) {
  for (const [signal, waitMilliseconds] of [["SIGTERM", stopGraceMilliseconds], ["SIGKILL", stopGraceMilliseconds]]) {
    signalProcessGroup(groupId, signal);
    const deadline = Date.now() + waitMilliseconds;
    while (Date.now() < deadline) {
      if (!processGroupAlive(groupId)) return true;
      await sleep(100);
    }
  }
  return !processGroupAlive(groupId);
}

// The scan's group is not the terminal's foreground group, so Ctrl-C reaches
// only this hook; it forwards the stop to the running scan.
let interruptedBy = null;
let stopActiveScan = null;

for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
  process.once(signal, () => {
    interruptedBy = signal;
    if (stopActiveScan) stopActiveScan(`the hook received ${signal}`);
    else process.exit(128 + constants.signals[signal]);
  });
}

async function runScope(cargoArguments, budgetMilliseconds, targetDirectory) {
  const child = spawn(cargoWrapper, cargoArguments, {
    cwd: repositoryRoot,
    detached: true,
    env: { ...process.env, HSM_CARGO_TARGET_DIR: targetDirectory },
    stdio: ["ignore", "pipe", "pipe"],
  });
  child.stdout.on("data", (chunk) => process.stdout.write(chunk));
  child.stderr.on("data", (chunk) => process.stderr.write(chunk));

  const exited = new Promise((resolveExit) => {
    child.once("error", (error) => resolveExit({ error }));
    child.once("exit", (status, signal) => resolveExit({ status, signal }));
  });
  if (child.pid === undefined) return { ...(await exited), stopped: null };

  let stopped = null;
  let requestStop;
  const stopRequested = new Promise((resolveStop) => {
    requestStop = (reason) => {
      stopped ??= reason;
      resolveStop();
    };
  });
  stopActiveScan = requestStop;
  const timer = setTimeout(() => requestStop("the advisory time budget expired"), budgetMilliseconds);
  const watchdog = setInterval(() => {
    const free = freeKibibytes(targetDirectory);
    if (free !== null && free < minimumFreeKibibytes) requestStop("free disk space fell below the build floor");
  }, 2_000);

  const finished = await Promise.race([exited, stopRequested]);
  clearTimeout(timer);
  clearInterval(watchdog);

  // Cargo waits for its jobs before a normal exit, and the group may hold a
  // daemon such as an sccache server that other builds share, so it is
  // cleared only after a stop or when the wrapper itself died by a signal.
  const cleared = stopped || finished?.signal ? await stopProcessGroup(child.pid) : true;
  stopActiveScan = null;
  return { ...(await exited), groupId: child.pid, stopped, cleared };
}

const targetDirectory = cargoTargetDirectory();
if (!dryRun) console.warn(`[rust complexity signal] Cargo target: ${targetDirectory}`);

const deadline = Date.now() + totalBudgetMilliseconds;
for (const scope of scopes.values()) {
  const manifest = relative(repositoryRoot, scope.manifest);
  const cargoArguments = [
    "clippy",
    "--quiet",
    "--manifest-path",
    manifest,
    ...scope.selector,
    "--no-deps",
    "--",
    "-A",
    "warnings",
    "-W",
    "clippy::cognitive_complexity",
    "-W",
    "clippy::excessive_nesting",
    "-W",
    "clippy::too_many_lines",
  ];

  console.warn(`[rust complexity signal] ${scope.files.join(", ")}\n  ${shellDisplay(["bash", "scripts/cargo-reliable.sh", ...cargoArguments])}`);
  if (dryRun) continue;

  const remainingBudget = deadline - Date.now();
  if (remainingBudget <= 0) {
    console.warn("[rust complexity signal] The advisory time budget is exhausted; remaining scopes were skipped and the commit remains unblocked.");
    break;
  }

  const refusal = buildGateRefusal(targetDirectory);
  if (refusal) {
    console.warn(`[rust complexity signal] Skipped: ${refusal}. The commit remains unblocked.`);
    break;
  }

  const result = await runScope(cargoArguments, remainingBudget, targetDirectory);
  if (result.cleared === false) {
    console.warn(`[rust complexity signal] Could not stop Cargo process group ${result.groupId}; check \`ps -eo pid,ppid,command | grep cargo\`.`);
  }
  if (interruptedBy) process.exit(128 + constants.signals[interruptedBy]);
  if (result.stopped) {
    console.warn(`[rust complexity signal] Stopped Clippy because ${result.stopped}; the commit remains unblocked.`);
    break;
  }
  if (result.error || result.status !== 0) {
    const detail = result.error?.message ?? `Clippy exited ${result.status ?? `on ${result.signal}`}`;
    console.warn(`[rust complexity signal] Advisory scan could not complete (${detail}); commit remains unblocked.`);
  }
}

process.exit(0);

#!/usr/bin/env node

import { spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { dirname, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const repositoryRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const cargoWrapper = resolve(repositoryRoot, "scripts/cargo-reliable.sh");
const arguments_ = process.argv.slice(2);
const dryRun = arguments_.includes("--dry-run");
const totalBudgetMilliseconds = 30_000;
const excludedPrefixes = [".claude/", "external/", "target/", "third_party/", "tools/"];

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
    console.warn("[rust complexity signal] The 30-second advisory budget is exhausted; remaining scopes were skipped and the commit remains unblocked.");
    break;
  }

  const result = spawnSync(cargoWrapper, cargoArguments, {
    cwd: repositoryRoot,
    encoding: "utf8",
    timeout: remainingBudget,
  });

  if (result.stdout.trim()) process.stdout.write(result.stdout);
  if (result.stderr.trim()) process.stderr.write(result.stderr);

  if (result.error || result.status !== 0) {
    const detail = result.error?.message ?? `Clippy exited ${result.status ?? "without a status"}`;
    console.warn(`[rust complexity signal] Advisory scan could not complete (${detail}); commit remains unblocked.`);
    if (result.error?.code === "ETIMEDOUT") break;
  }
}

process.exit(0);

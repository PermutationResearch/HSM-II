#!/usr/bin/env node

import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { dirname, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const repositoryRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const consoleRoot = resolve(repositoryRoot, "web/company-console");
const consolePrefix = `web${sep}company-console${sep}`;
const analyzableExtension = /\.(?:[cm]?[jt]sx?)$/u;

const excludedPrefixes = [
  `tools${sep}oxlint${sep}anti-slop${sep}`,
  `architecture${sep}components${sep}`,
  `architecture${sep}core${sep}`,
  `architecture${sep}stores${sep}`,
];
const excludedFiles = new Set([`architecture${sep}measured.generated.ts`]);

function stagedPaths() {
  const result = spawnSync(
    "git",
    ["diff", "--cached", "--name-only", "--diff-filter=ACMR", "-z", "--", "web/company-console"],
    { cwd: repositoryRoot, encoding: "utf8" },
  );

  if (result.error || result.status !== 0) {
    const detail = result.error?.message ?? (result.stderr.trim() || "git diff failed");
    console.warn(`[complexity signal] Could not inspect staged files: ${detail}`);
    return [];
  }

  return result.stdout.split("\0").filter(Boolean);
}

function requestedPaths(arguments_) {
  const filesIndex = arguments_.indexOf("--files");
  return filesIndex === -1 ? stagedPaths() : arguments_.slice(filesIndex + 1);
}

function consoleRelativePath(path) {
  if (existsSync(resolve(consoleRoot, path))) return path;
  const absolutePath = resolve(repositoryRoot, path);
  return relative(consoleRoot, absolutePath);
}

function isAnalyzable(path) {
  if (!path || path.startsWith(`..${sep}`) || path === "..") return false;
  if (!analyzableExtension.test(path) || !existsSync(resolve(consoleRoot, path))) return false;
  if (excludedFiles.has(path)) return false;
  return !excludedPrefixes.some((prefix) => path.startsWith(prefix));
}

const files = [
  ...new Set(
    requestedPaths(process.argv.slice(2))
      .map((path) => path.startsWith(consolePrefix) ? path.slice(consolePrefix.length) : consoleRelativePath(path))
      .filter(isAnalyzable),
  ),
];

if (files.length === 0) process.exit(0);

console.warn(`
[complexity signal] Inspecting ${files.length} staged Company Console source file${files.length === 1 ? "" : "s"}.
[complexity signal] A score above 20 is a prompt to look, not proof that the code is bad.
[complexity signal] Ask what the branches mean: mixed responsibilities, policy/state transitions,
[complexity signal] error or authority paths, and whether named extraction would clarify the domain.
[complexity signal] Do not refactor merely to make the number smaller.
`);

const oxlint = resolve(consoleRoot, "node_modules/.bin/oxlint");
if (!existsSync(oxlint)) {
  console.warn("[complexity signal] Oxlint is not installed; advisory scan skipped. Run npm install in web/company-console.");
  process.exit(0);
}

const result = spawnSync(
  oxlint,
  [
    "--config",
    "oxlint.complexity-signal.config.mjs",
    "--allow",
    "all",
    "--warn",
    "complexity",
    "--format",
    "stylish",
    ...files,
  ],
  { cwd: consoleRoot, encoding: "utf8" },
);

if (result.stdout.trim()) process.stdout.write(result.stdout);
if (result.stderr.trim()) process.stderr.write(result.stderr);

if (result.error || result.status !== 0) {
  const detail = result.error?.message ?? `Oxlint exited ${result.status ?? "without a status"}`;
  console.warn(`[complexity signal] Advisory scan could not complete (${detail}); commit remains unblocked.`);
}

process.exit(0);

#!/usr/bin/env node
// Measure the checkout as a code map: every tracked source file with its line
// count, whether it is a test, and how many commits touched it recently.
//
//   company-os map [--json | --summary] [--days <n>] [--top <n>] [--root <dir>]
//
// --json (the default) prints every file. --summary prints the totals, the
// hottest files, and per-area rollups only; the Tern cockpit reads that form.
// "Edits" counts non-merge commits on the checked-out history that touched the
// file in the window. Only tracked files are measured, so build output and
// ignored trees never appear. Read-only.
import { spawnSync } from "node:child_process";
import { readFileSync, statSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
export const SCHEMA = "hsm.company_os.code_map.v1";
export const SUMMARY_SCHEMA = "hsm.company_os.code_map_summary.v1";
export const SOURCE_EXTENSIONS = new Set([
  "rs",
  "ts",
  "tsx",
  "js",
  "jsx",
  "mjs",
  "cjs",
  "css",
  "py",
  "luau",
]);
// Larger tracked files are generated or vendored blobs, not code anyone edits.
const MAX_FILE_BYTES = 2 * 1024 * 1024;
const DEFAULT_DAYS = 60;
const DEFAULT_TOP = 10;
const TEST_DIRS = new Set(["test", "tests", "__tests__", "test_suite"]);

function fail(message, code = 1) {
  process.stderr.write(`company-os map: ${message}\n`);
  process.exit(code);
}

function usage() {
  process.stdout.write(
    "Usage: company-os map [--json | --summary] [--days <n>] [--top <n>] [--root <dir>]\n\n" +
      "Prints one JSON document measuring every tracked source file: lines,\n" +
      "test or production, and commits that touched it in the last <n> days\n" +
      `(default ${DEFAULT_DAYS}). --summary prints totals, the hottest files and\n` +
      "per-area rollups instead of every file. Read-only.\n",
  );
}

function positiveInt(flag, raw) {
  const value = Number(raw);
  if (!Number.isInteger(value) || value < 1) fail(`${flag} needs a positive integer`, 2);
  return value;
}

export function parseArgs(argv) {
  const options = { mode: "json", days: DEFAULT_DAYS, top: DEFAULT_TOP, root: ROOT, help: false };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--json") options.mode = "json";
    else if (arg === "--summary") options.mode = "summary";
    else if (arg === "--days") options.days = positiveInt(arg, argv[++index]);
    else if (arg === "--top") options.top = positiveInt(arg, argv[++index]);
    else if (arg === "--root") {
      const value = argv[++index];
      if (!value) fail("--root needs a directory", 2);
      options.root = resolve(value);
    } else if (arg === "-h" || arg === "--help") options.help = true;
    else fail(`unknown argument: ${arg}`, 2);
  }
  return options;
}

export function isSourcePath(path) {
  const dot = path.lastIndexOf(".");
  return dot > path.lastIndexOf("/") && SOURCE_EXTENSIONS.has(path.slice(dot + 1));
}

export function isTestPath(path) {
  const segments = path.split("/");
  const name = segments.pop() ?? "";
  if (segments.some((segment) => TEST_DIRS.has(segment))) return true;
  return (
    /\.(test|spec)\.[cm]?[jt]sx?$/.test(name) ||
    /_test\.(rs|py)$/.test(name) ||
    /^test_.*\.py$/.test(name) ||
    name === "tests.rs"
  );
}

export function countLines(buffer) {
  if (buffer.length === 0) return 0;
  let lines = 0;
  // indexOf runs natively; a loop over every byte took most of the time of a map.
  for (let at = buffer.indexOf(10); at !== -1; at = buffer.indexOf(10, at + 1)) lines += 1;
  return buffer[buffer.length - 1] === 10 ? lines : lines + 1;
}

// Parses `git log -z --format=%x01 --name-only` output: one \x01 per commit,
// then the NUL-terminated paths it touched. -z keeps paths raw: git otherwise
// C-quotes names containing quotes, tabs or backslashes, which would never
// match the raw paths `git ls-files -z` returns. A path counts once per commit.
export function parseChurn(logText) {
  const edits = new Map();
  for (const commit of logText.split("\x01")) {
    // The first NUL ends the (empty) format line; git then emits one newline
    // before the first path of the commit.
    const [, ...rest] = commit.split("\0");
    const paths = new Set(
      rest.map((path, index) => (index === 0 ? path.replace(/^\n/, "") : path)).filter(Boolean),
    );
    for (const path of paths) edits.set(path, (edits.get(path) ?? 0) + 1);
  }
  return edits;
}

export function buildCodeMap({ root, head, days, generatedAt, files, edits }) {
  const entries = files
    .map(({ path, lines }) => ({
      path,
      lines,
      test: isTestPath(path),
      edits: edits.get(path) ?? 0,
    }))
    .sort((a, b) => a.path.localeCompare(b.path));
  const totals = { files: entries.length, lines: 0, testLines: 0, edits: 0 };
  for (const entry of entries) {
    totals.lines += entry.lines;
    totals.edits += entry.edits;
    if (entry.test) totals.testLines += entry.lines;
  }
  return { schema: SCHEMA, root, head, generatedAt, days, totals, files: entries };
}

export function summarizeCodeMap(map, top) {
  const hottest = map.files
    .filter((file) => file.edits > 0)
    .sort((a, b) => b.edits - a.edits || b.lines - a.lines || a.path.localeCompare(b.path))
    .slice(0, top);
  const areas = new Map();
  for (const file of map.files) {
    const name = file.path.includes("/") ? file.path.slice(0, file.path.indexOf("/")) : ".";
    const area = areas.get(name) ?? { name, files: 0, lines: 0, edits: 0 };
    area.files += 1;
    area.lines += file.lines;
    area.edits += file.edits;
    areas.set(name, area);
  }
  const { files: _files, schema: _schema, ...rest } = map;
  return {
    schema: SUMMARY_SCHEMA,
    ...rest,
    hottest,
    areas: [...areas.values()].sort((a, b) => b.edits - a.edits || b.lines - a.lines),
  };
}

function git(root, args, { allowFailure = false } = {}) {
  const result = spawnSync("git", ["-C", root, "-c", "core.quotePath=false", ...args], {
    encoding: "utf8",
    maxBuffer: 256 * 1024 * 1024,
  });
  if (result.error) fail(`git failed: ${result.error.message}`);
  if (result.status !== 0) {
    if (allowFailure) return "";
    fail(`git ${args[0]} failed: ${result.stderr.trim()}`);
  }
  return result.stdout;
}

export function measureCheckout({ root, days, now = new Date() }) {
  // `--verify --quiet` exits 1 on an unborn HEAD (no commits yet): no head, no churn.
  const head =
    git(root, ["rev-parse", "--verify", "--quiet", "HEAD"], { allowFailure: true }).trim() || null;
  const files = [];
  for (const path of git(root, ["ls-files", "-z"]).split("\0")) {
    if (!path || !isSourcePath(path)) continue;
    const absolute = join(root, path);
    let size;
    try {
      const stat = statSync(absolute);
      if (!stat.isFile()) continue;
      size = stat.size;
    } catch {
      continue; // tracked but deleted in the working tree
    }
    if (size > MAX_FILE_BYTES) continue;
    files.push({ path, lines: countLines(readFileSync(absolute)) });
  }
  // --relative: when --root is a subdirectory of the repo, report paths relative
  // to it (the base `ls-files` uses) and ignore commits touching only outside it.
  const log = head
    ? git(root, [
        "log",
        "-z",
        "--relative",
        `--since=${days}.days.ago`,
        "--no-merges",
        "--no-renames",
        "--format=%x01",
        "--name-only",
      ])
    : "";
  return buildCodeMap({
    root,
    head,
    days,
    generatedAt: now.toISOString(),
    files,
    edits: parseChurn(log),
  });
}

function main() {
  const options = parseArgs(process.argv.slice(2));
  if (options.help) {
    usage();
    return;
  }
  const map = measureCheckout(options);
  const document = options.mode === "summary" ? summarizeCodeMap(map, options.top) : map;
  process.stdout.write(`${JSON.stringify(document)}\n`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) main();

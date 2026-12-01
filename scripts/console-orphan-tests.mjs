#!/usr/bin/env node
// Fails when a tracked test file in the Company Console is not run by its
// package test script chain. A test that nothing runs is not coverage, and it reads as
// coverage forever (tasks/lessons.md, "Remediation completed" needs a
// reachable test).
//
// The chain is `pretest`, `test` and `posttest`, plus every script they reach
// through `npm run <name>`, `npm test`, or `bun run <name>`, with that script's
// own pre/post hooks. Commands targeting another package (`npm --prefix`,
// `bun --cwd`) and Bun's built-in `bun test` are not package script edges.
//
// The allowlist holds the files that were already outside the chain when this
// guard landed (2026-10-17). It may only shrink: an entry that is now run, or
// no longer exists, must be removed.
//
//   node scripts/console-orphan-tests.mjs          # check, exit 1 on a violation
//   node scripts/console-orphan-tests.mjs --list   # print the current orphans
//
// --package <dir> and --allowlist <file> override the defaults. Exit status:
// 0 clean, 1 violation, 2 usage error.

import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, posix, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const TEST_FILE = /\.(?:test|spec)\.[cm]?[jt]sx?$/;
const TEST_TOKEN = /(?<![\w./-])((?:\.\/)?[\w./-]+\.(?:test|spec)\.[cm]?[jt]sx?)(?![\w.-])/g;
const NPM_SCRIPT = /\bnpm\s+(run-script|run|test|t)\b(?:\s+-{1,2}[\w-]+)*\s*([\w:.-]*)/g;
const BUN_SCRIPT = /\bbun(?:\s+(?:--silent|-s))*\s+run(?:\s+(?:--silent|-s))*\s+([\w.][\w:.-]*)/g;

function usage(message) {
  console.error(`console-orphan-tests: ${message}`);
  process.exit(2);
}

function parseArgs(argv) {
  const options = {
    packageDir: join(root, "web/company-console"),
    allowlist: join(root, "scripts/console-orphan-tests.allowlist"),
    list: false,
  };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--list") options.list = true;
    else if (arg === "--package" && argv[index + 1]) options.packageDir = resolve(argv[++index]);
    else if (arg === "--allowlist" && argv[index + 1]) options.allowlist = resolve(argv[++index]);
    else usage(`unknown argument ${arg}`);
  }
  return options;
}

function reachableTests(scripts) {
  const seen = new Set();
  const found = new Set();
  const visit = (name) => {
    for (const script of [`pre${name}`, name, `post${name}`]) {
      if (seen.has(script) || typeof scripts[script] !== "string") continue;
      seen.add(script);
      for (const [, path] of scripts[script].matchAll(TEST_TOKEN)) found.add(posix.normalize(path));
      for (const [, verb, target] of scripts[script].matchAll(NPM_SCRIPT)) {
        visit(verb === "test" || verb === "t" ? "test" : target);
      }
      for (const [, target] of scripts[script].matchAll(BUN_SCRIPT)) visit(target);
    }
  };
  visit("test");
  return found;
}

function trackedTests(packageDir) {
  const listing = execFileSync("git", ["ls-files", "-z", "--", "."], {
    cwd: packageDir,
    encoding: "utf8",
  });
  return listing.split("\0").filter((path) => TEST_FILE.test(path));
}

function readAllowlist(path) {
  if (!existsSync(path)) return new Set();
  return new Set(
    readFileSync(path, "utf8")
      .split("\n")
      .map((line) => line.replace(/(^|\s)#.*$/, "").trim())
      .filter((line) => line && !line.startsWith("#")),
  );
}

const options = parseArgs(process.argv.slice(2));
const manifest = join(options.packageDir, "package.json");
if (!existsSync(manifest)) usage(`${manifest} not found`);
const scripts = JSON.parse(readFileSync(manifest, "utf8")).scripts ?? {};
const run = reachableTests(scripts);
const tests = trackedTests(options.packageDir);
const orphans = tests.filter((path) => !run.has(path)).sort();

if (options.list) {
  for (const path of orphans) console.log(path);
  process.exit(0);
}

const packageName = relative(process.cwd(), options.packageDir) || ".";
const allowlistName = relative(process.cwd(), options.allowlist);
const allowed = readAllowlist(options.allowlist);
const unlisted = orphans.filter((path) => !allowed.has(path));
const stale = [...allowed].filter((path) => !orphans.includes(path)).sort();

for (const path of unlisted) {
  console.error(
    `${packageName}/${path}: not run by the package test script. Add it to the test chain in ${packageName}/package.json, or delete it.`,
  );
}
for (const path of stale) {
  console.error(
    `${allowlistName}: remove ${path}; the package test script runs it now, or it no longer exists.`,
  );
}
if (unlisted.length || stale.length) process.exit(1);
console.log(
  `console-orphan-tests: ${tests.length} tests, ${tests.length - orphans.length} run by the package test script, ` +
    `${orphans.length} allowlisted outside it (the list may only shrink).`,
);

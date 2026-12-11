#!/usr/bin/env node
// Prepares declared suite dependencies. Plans are reviewable; execution never
// falls back to an unfrozen install, suppresses install scripts, or retries.
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, statSync } from "node:fs";
import { dirname, join, posix, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const scriptDirectory = dirname(fileURLToPath(import.meta.url));
const env = Object.fromEntries(
  Object.entries(process.env).filter(
    ([name]) => !name.startsWith("GIT_") && name !== "NODE_TEST_CONTEXT",
  ),
);

function capture(command, args, cwd) {
  const result = spawnSync(command, args, { cwd, env, encoding: "utf8" });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(result.stderr.trim() || `${command} discovery failed`);
  return result.stdout;
}

function preparation(root, selected) {
  const inventory = JSON.parse(
    capture(
      process.execPath,
      [join(scriptDirectory, "ci-suite-inventory.mjs"), "list", "--root", root],
      root,
    ),
  );
  const suite = inventory.suites.find(({ id }) => id === selected);
  if (!suite) throw new Error(`unknown suite: ${selected}`);
  const tracked = new Set(capture("git", ["ls-files", "-z"], root).split("\0").filter(Boolean));
  const commands = [];
  const installed = new Set();
  const requiredDependencyRoots = [];
  const requiredArtifacts = [];
  const add = (label, runner, args, cwd = ".", phase = "setup") =>
    commands.push({ phase, label, runner, args, cwd });
  const installPackage = (directory) => {
    if (installed.has(directory)) return;
    const manifest = posix.join(directory, "package.json");
    if (!tracked.has(manifest))
      throw new Error(`required tracked package manifest is missing: ${manifest}`);
    const pkg = JSON.parse(readFileSync(join(root, manifest), "utf8"));
    installed.add(directory);
    if (Object.keys({ ...pkg.dependencies, ...pkg.devDependencies }).length === 0) return;
    if (pkg.packageManager && !/^(?:bun|npm)@/.test(pkg.packageManager)) {
      throw new Error(
        `${directory}: unsupported package manager ${pkg.packageManager}; no unfrozen fallback`,
      );
    }
    const has = (name) => tracked.has(posix.join(directory, name));
    const bun =
      pkg.packageManager?.startsWith("bun@") ||
      (!pkg.packageManager && (has("bun.lock") || has("bun.lockb")));
    const lockfiles = bun
      ? ["bun.lock", "bun.lockb"]
      : ["package-lock.json", "npm-shrinkwrap.json"];
    if (!lockfiles.some(has))
      throw new Error(`${directory}: no matching tracked lockfile; refusing an unfrozen install`);
    if (process.env.CI_DEPENDENCIES_CACHED === "true") {
      requiredDependencyRoots.push(posix.join(directory, "node_modules"));
      return;
    }
    add(
      `install ${directory}`,
      bun ? "bun" : "npm",
      bun ? ["install", "--frozen-lockfile"] : ["ci"],
      directory,
    );
  };

  if (suite.kind === "python") {
    const requirements = suite.requirements?.files ?? [];
    const packages = suite.requirements?.additionalPackages ?? [];
    for (const path of requirements)
      if (!tracked.has(path)) throw new Error(`requirements file is not tracked: ${path}`);
    if (requirements.length || packages.length)
      add("install Python suite dependencies", "python3", [
        "-m",
        "pip",
        "install",
        ...requirements.flatMap((path) => ["-r", path]),
        ...packages,
      ]);
  } else {
    if (suite.id === "node:web/research/tests") {
      // Research imports the JSON runtime directly, independent of the parent dashboard package.
      installPackage("web/research/core/json-runtime");
    } else if (suite.kind === "package") installPackage(suite.cwd);
    else if (suite.requirements?.manifest)
      installPackage(posix.dirname(suite.requirements.manifest));
    const console = "web/company-console";
    if (["node:scripts", "node:console-orphans", "node:skills/anatomy/scripts"].includes(suite.id))
      installPackage(console);
    // The research tests import the visual catalog, whose json-render packages live in their own package.
    if (suite.id === "node:web/research/tests") installPackage("web/research/core/json-runtime");
    if (suite.id === "node:console-orphans") {
      installPackage("integrations/company-os-openui");
      requiredArtifacts.push("web/company-console/.next/BUILD_ID");
    }
    if (suite.id === "package:integrations/company-os-chatgpt") {
      installPackage("services/company-os-mcp-server");
      add(
        "build ChatGPT integration",
        "bun",
        ["run", "build"],
        "integrations/company-os-chatgpt",
        "build",
      );
      requiredArtifacts.push("integrations/company-os-chatgpt/dist/server.js");
    }
    let browserPackage;
    if (
      [
        "package:web/company-console",
        "node:console-orphans",
        "node:skills/anatomy/scripts",
      ].includes(suite.id)
    )
      browserPackage = console;
    else if (suite.id === "package:web/market-desk") browserPackage = "web/market-desk";
    if (browserPackage) {
      add(
        "install Chromium for browser tests",
        "npx",
        ["--no-install", "playwright", "install", "--with-deps", "chromium"],
        browserPackage,
      );
      add(
        "publish installed Chromium executable",
        "node",
        [
          "-e",
          `
const { chromium } = require("playwright");
const { accessSync, appendFileSync, constants } = require("node:fs");
const executable = chromium.executablePath();
accessSync(executable, constants.X_OK);
if (process.env.GITHUB_ENV) appendFileSync(process.env.GITHUB_ENV,
  "HSM_CHROME_EXECUTABLE=" + executable + "\\nCHROME_PATH=" + executable + "\\n");
console.log("verified Chromium executable: " + executable);
`,
        ],
        browserPackage,
      );
    }
    if (suite.id === "package:crates/hsm-agent-bindings") {
      if (!tracked.has("scripts/cargo-reliable.sh"))
        throw new Error("native binding preparation requires the tracked Cargo build wrapper");
      add(
        "build Node native bindings",
        "bash",
        [
          "scripts/cargo-reliable.sh",
          "build",
          "--locked",
          "--features",
          "node",
          "-p",
          "hsm-agent-bindings",
        ],
        ".",
        "build",
      );
    }
  }
  const prerequisites = [...(suite.requirements?.notes ?? [])];
  if (suite.id === "node:console-orphans")
    prerequisites.push(
      "Console orphan tests need an actual production .next build artifact from the workflow's explicit bun run build step; dependency installation is not a build.",
    );
  if (suite.id === "package:integrations/company-os-chatgpt")
    prerequisites.push(
      "ChatGPT integration imports MCP service sources and dependencies; its tests require the actual built dist/server.js.",
    );
  for (const path of requiredDependencyRoots)
    commands.push({
      phase: "verify",
      label: `verify cached dependencies ${path}`,
      check: "directory",
      path,
    });
  for (const path of requiredArtifacts)
    commands.push({
      phase: "verify",
      label: `verify build artifact ${path}`,
      check: "artifact",
      path,
    });
  const phases = Object.fromEntries(
    ["setup", "build", "verify"].map((phase) => [
      phase,
      commands.filter((command) => command.phase === phase),
    ]),
  );
  return {
    suite: suite.id,
    profile: suite.profile,
    commands: Object.values(phases).flat(),
    phases,
    requiredDependencyRoots,
    requiredArtifacts,
    prerequisites,
  };
}

function main(argv) {
  let root = resolve(scriptDirectory, "..");
  let selected;
  let plan = false;
  let phase = "all";
  while (argv.length) {
    const option = argv.shift();
    if (option === "--root" && argv[0]) root = resolve(argv.shift());
    else if (option === "--suite" && argv[0]) selected = argv.shift();
    else if (option === "--phase" && argv[0]) phase = argv.shift();
    else if (option === "--plan") plan = true;
    else throw new Error(`unknown or missing argument: ${option}`);
  }
  if (!selected?.trim()) throw new Error("a nonempty --suite ID is required");
  if (!["setup", "build", "verify", "all"].includes(phase))
    throw new Error(`unknown preparation phase: ${phase}`);
  const result = preparation(root, selected);
  const commands = phase === "all" ? result.commands : result.phases[phase];
  if (plan) {
    console.log(JSON.stringify({ ...result, phase, commands }, null, 2));
    return 0;
  }
  for (const command of commands) {
    console.error(`ci-prepare-suite: ${command.label}`);
    if (command.check === "directory") {
      if (
        !existsSync(join(root, command.path)) ||
        !statSync(join(root, command.path)).isDirectory()
      ) {
        throw new Error(
          `dependency cache reported a hit but required node_modules is missing: ${command.path}`,
        );
      }
      continue;
    }
    if (command.check === "artifact") {
      if (!existsSync(join(root, command.path)))
        throw new Error(
          `actual production build artifact is required: ${command.path}; installing dependencies cannot replace a build`,
        );
      continue;
    }
    const child = spawnSync(command.runner, command.args, {
      cwd: join(root, command.cwd),
      env,
      stdio: "inherit",
    });
    if (child.error) {
      console.error(`ci-prepare-suite: command could not start (${child.error.code})`);
      return child.error.code === "ENOENT" ? 127 : 126;
    }
    if (child.status !== 0) return child.status ?? 1;
  }
  return 0;
}

try {
  process.exitCode = main(process.argv.slice(2));
} catch (error) {
  console.error(`ci-prepare-suite: ${error.message}`);
  process.exitCode = 2;
}

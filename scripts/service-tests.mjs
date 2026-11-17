#!/usr/bin/env node
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { availableParallelism, tmpdir } from "node:os";
import { join, resolve } from "node:path";

let status = 0;
const packages = [];
for (const input of process.argv.slice(2)) {
  const directory = resolve(input);
  const manifest = join(directory, "package.json");
  if (!existsSync(manifest)) continue;
  try {
    const metadata = JSON.parse(readFileSync(manifest, "utf8"));
    if (!metadata.scripts?.test) continue;
    const bun =
      metadata.packageManager?.startsWith("bun@") ||
      (!metadata.packageManager && existsSync(join(directory, "bun.lock")));
    const command = bun ? (process.env.HSM_CI_BUN ?? "bun") : "npm";
    const args = bun ? ["run", "test"] : ["test"];
    const dependencies = Object.keys({ ...metadata.dependencies, ...metadata.devDependencies });
    const modules = join(directory, "node_modules");
    if (dependencies.length && (!existsSync(modules) || !statSync(modules).isDirectory())) {
      console.error(
        `${input} has no node_modules. Install it: ${bun ? `bun --cwd ${input} install --frozen-lockfile` : `npm --prefix ${input} ci`}`,
      );
      status = 1;
      continue;
    }
    packages.push({ input, directory, command, args, label: bun ? "bun run test" : "npm test" });
  } catch (error) {
    console.error(`${input}: ${error.message}`);
    status = 1;
  }
}

const cores = availableParallelism();
const parallelism = Math.min(2, cores, packages.length);
const concurrency = parallelism ? Math.floor(cores / parallelism) : 1;
const env = Object.fromEntries(
  Object.entries(process.env).filter(([key]) => key !== "NODE_TEST_CONTEXT"),
);
// Node rejects --test-concurrency in NODE_OPTIONS. Package scripts resolve
// `node` through this launcher; the native binary and inherited options stay
// intact, and Node forwards the CLI limit to its test-worker children.
const launcher = parallelism ? mkdtempSync(join(tmpdir(), "hsm-service-node-")) : null;
if (launcher) {
  const binary = process.execPath.replaceAll("'", "'\"'\"'");
  writeFileSync(
    join(launcher, "node"),
    `#!/bin/sh\nexec '${binary}' --test-concurrency=${concurrency} "$@"\n`,
    { mode: 0o755 },
  );
  env.PATH = `${launcher}:${env.PATH ?? ""}`;
}
let next = 0;

async function worker() {
  while (next < packages.length) {
    const entry = packages[next++];
    console.log(`\n== ${entry.input} tests (${entry.label}; Node test concurrency ${concurrency})`);
    await new Promise((complete) => {
      const child = spawn(entry.command, entry.args, {
        cwd: entry.directory,
        env,
        stdio: "inherit",
      });
      child.once("error", (error) => {
        console.error(`${entry.input}: could not start ${entry.label}: ${error.message}`);
        status = 1;
      });
      child.once("close", (code, signal) => {
        if (code !== 0) {
          console.error(`${entry.input}: ${entry.label} failed (exit=${code}, signal=${signal})`);
          status = 1;
        }
        complete();
      });
    });
  }
}

try {
  await Promise.all(Array.from({ length: parallelism }, () => worker()));
} finally {
  if (launcher) rmSync(launcher, { recursive: true, force: true });
}
process.exitCode = status;

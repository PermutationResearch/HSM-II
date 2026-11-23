#!/usr/bin/env node
// Exact-revision binary handoff, not a test-result or credential cache.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { createReadStream, lstatSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const rootDefault = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const variants = {
  default: { features: ["default"], files: ["hsm-eval", "hsm_trace2skill", "world.bincode"] },
  "ollama-tui": {
    features: ["default", "ollama-provider", "tui-surfaces"],
    files: ["hsm-eval", "hsm_trace2skill"],
  },
};

function options(args) {
  const result = { command: args.shift(), root: rootDefault };
  const names = {
    "--directory": "directory",
    "--root": "root",
    "--variant": "variant",
    "--revision": "revision",
    "--toolchain": "toolchain",
    "--target": "target",
    "--platform": "platform",
    "--run-id": "run",
    "--attempt": "attempt",
  };
  while (args.length) {
    const flag = args.shift();
    if (!names[flag] || !args[0]) throw new Error(`unknown option or missing value: ${flag}`);
    result[names[flag]] = args.shift();
  }
  if (!["create", "verify"].includes(result.command))
    throw new Error("create or verify is required");
  for (const name of Object.values(names))
    if (!String(result[name] ?? "").trim()) throw new Error(`missing ${name}`);
  if (!variants[result.variant]) throw new Error("unknown feature variant");
  if (!/^[0-9a-f]{40}$/.test(result.revision))
    throw new Error("full source commit SHA is required");
  if (!/^\d+$/.test(result.run) || !/^[1-9]\d*$/.test(result.attempt))
    throw new Error("current run and attempt are required");
  result.root = resolve(result.root);
  result.directory = resolve(result.directory);
  return result;
}

function git(root, args) {
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([name]) => !name.startsWith("GIT_")),
  );
  const child = spawnSync("git", args, { cwd: root, env, encoding: "utf8" });
  if (child.error) throw child.error;
  if (child.status !== 0) throw new Error(child.stderr.trim() || "cannot verify source tree");
  return child.stdout.trim();
}

function identity(opts) {
  if (git(opts.root, ["rev-parse", "HEAD"]) !== opts.revision)
    throw new Error("artifact revision differs from checked-out source");
  if (git(opts.root, ["status", "--porcelain", "--untracked-files=all"]))
    throw new Error("source tree is dirty; no prebuilt substitution is allowed");
  return {
    schema: "hsm.ci.cognitive-artifact.v1",
    revision: opts.revision,
    variant: opts.variant,
    features: variants[opts.variant].features,
    profile: "dev",
    toolchain: opts.toolchain,
    target: opts.target,
    platform: opts.platform,
    run: opts.run,
    attempt: opts.attempt,
  };
}

async function payload(opts) {
  const files = {};
  for (const name of variants[opts.variant].files) {
    const path = join(opts.directory, name);
    const stat = lstatSync(path);
    if (!stat.isFile() || stat.isSymbolicLink() || stat.size === 0)
      throw new Error(`missing regular nonempty payload: ${name}`);
    if (name !== "world.bincode" && !(stat.mode & 0o111))
      throw new Error(`binary is not executable: ${name}`);
    const hash = createHash("sha256");
    for await (const chunk of createReadStream(path)) hash.update(chunk);
    files[name] = { bytes: stat.size, sha256: hash.digest("hex") };
  }
  return files;
}

try {
  const opts = options(process.argv.slice(2));
  const expected = identity(opts);
  const manifestPath = join(opts.directory, "manifest.json");
  if (opts.command === "create") {
    const manifest = { ...expected, files: await payload(opts) };
    writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`, { flag: "wx" });
    process.stdout.write(`${JSON.stringify(manifest)}\n`);
  } else {
    const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
    for (const [key, value] of Object.entries(expected)) {
      if (JSON.stringify(manifest[key]) !== JSON.stringify(value))
        throw new Error(`artifact ${key} mismatch`);
    }
    const files = await payload(opts);
    if (JSON.stringify(manifest.files) !== JSON.stringify(files))
      throw new Error("artifact payload hash/size mismatch");
    process.stdout.write(`${JSON.stringify({ verified: true, ...expected })}\n`);
  }
} catch (error) {
  process.stderr.write(`ci-cognitive-artifact: ${error.message}\n`);
  process.exitCode = 2;
}

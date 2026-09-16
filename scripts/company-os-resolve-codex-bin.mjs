#!/usr/bin/env node
import { accessSync, constants, readFileSync, realpathSync, statSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";

const entry = process.argv[2];
if (!entry) throw new Error("Codex executable path is required");
const resolved = realpathSync(entry);
accessSync(resolved, constants.X_OK);
if (!statSync(resolved).isFile()) throw new Error("Codex executable must resolve to a regular file");

const prefix = readFileSync(resolved).subarray(0, 128).toString("utf8");
if (!prefix.startsWith("#!")) {
  console.log(resolved);
  process.exit(0);
}
if (!prefix.split(/\r?\n/u)[0].includes("node")) {
  throw new Error("Codex executable is a script wrapper; configure its native binary explicitly");
}

const targets = {
  "darwin:arm64": ["aarch64-apple-darwin", "@openai/codex-darwin-arm64"],
  "darwin:x64": ["x86_64-apple-darwin", "@openai/codex-darwin-x64"],
  "linux:arm64": ["aarch64-unknown-linux-musl", "@openai/codex-linux-arm64"],
  "linux:x64": ["x86_64-unknown-linux-musl", "@openai/codex-linux-x64"],
};
const target = targets[`${process.platform}:${process.arch}`];
if (!target) throw new Error(`unsupported Codex platform ${process.platform}:${process.arch}`);
const [triple, packageName] = target;
const packageRoot = realpathSync(join(dirname(resolved), ".."));
const require = createRequire(resolved);
let vendorRoot;
try {
  vendorRoot = join(dirname(require.resolve(`${packageName}/package.json`)), "vendor");
} catch {
  vendorRoot = join(packageRoot, "vendor");
}
const nativeBinary = realpathSync(join(vendorRoot, triple, "bin", "codex"));
accessSync(nativeBinary, constants.X_OK);
if (!statSync(nativeBinary).isFile()) throw new Error("Codex native binary is unavailable");
console.log(nativeBinary);

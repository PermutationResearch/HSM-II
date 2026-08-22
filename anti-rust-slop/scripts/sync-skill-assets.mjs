#!/usr/bin/env node
import {
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
} from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const destination = join(root, "skills/install-anti-rust-slop/assets/anti-rust-slop");
const checkOnly = process.argv.slice(2).includes("--check");
const canonicalEntries = [
  ".gitignore",
  "Cargo.lock",
  "Cargo.toml",
  "LICENSE",
  "policy.toml",
  "schemas",
  "src",
];

function bundledPath(path) {
  return path === "Cargo.toml" ? "Cargo.toml.template" : path;
}

function filesUnder(path) {
  if (!existsSync(path)) return [];
  if (!statSync(path).isDirectory()) return [path];
  return readdirSync(path, { withFileTypes: true })
    .flatMap((entry) => filesUnder(join(path, entry.name)))
    .sort();
}

function snapshot(base, entries) {
  const values = new Map();
  for (const entry of entries) {
    for (const path of filesUnder(join(base, entry))) {
      values.set(relative(base, path), readFileSync(path));
    }
  }
  return values;
}

function compare(left, right) {
  const keys = new Set([...left.keys(), ...right.keys()]);
  return [...keys]
    .sort()
    .filter(
      (key) => !left.has(key) || !right.has(key) || !left.get(key).equals(right.get(key)),
    );
}

const canonical = new Map(
  [...snapshot(root, canonicalEntries)].map(([path, contents]) => [bundledPath(path), contents]),
);
const vendored = snapshot(destination, ["."]);
const differences = compare(canonical, vendored);

if (checkOnly) {
  if (differences.length > 0) {
    console.error("Skill assets are out of sync:");
    for (const difference of differences) console.error(`- ${difference}`);
    process.exit(1);
  }
  console.log(`Skill assets match ${canonical.size} canonical files.`);
  process.exit(0);
}

rmSync(destination, { recursive: true, force: true });
mkdirSync(destination, { recursive: true });
for (const entry of canonicalEntries) {
  cpSync(join(root, entry), join(destination, bundledPath(entry)), { recursive: true });
}
console.log(`Synchronized ${canonical.size} files into ${destination}`);

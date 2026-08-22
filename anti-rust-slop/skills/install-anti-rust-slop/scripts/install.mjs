#!/usr/bin/env node
import {
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  renameSync,
  statSync,
} from "node:fs";
import { dirname, isAbsolute, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const skillRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const source = resolve(skillRoot, "assets/anti-rust-slop");
const repository = resolve(process.cwd());
const arguments_ = process.argv.slice(2);
const targetArgument =
  arguments_.find((argument) => !argument.startsWith("--")) ?? "tools/anti-rust-slop";
const dryRun = arguments_.includes("--dry-run");

if (!existsSync(resolve(repository, "Cargo.toml"))) {
  console.error(`No Cargo.toml found at repository root ${repository}`);
  process.exit(1);
}
if (isAbsolute(targetArgument)) {
  console.error("The install destination must be repository-relative.");
  process.exit(1);
}

const target = resolve(repository, targetArgument);
if (target !== repository && !target.startsWith(`${repository}${sep}`)) {
  console.error(`Install destination must stay inside ${repository}`);
  process.exit(1);
}

function filesUnder(path) {
  if (!existsSync(path)) return [];
  if (!statSync(path).isDirectory()) return [path];
  return readdirSync(path, { withFileTypes: true })
    .flatMap((entry) => filesUnder(resolve(path, entry.name)))
    .sort();
}

function snapshot(base, bundled = false) {
  const values = new Map();
  for (const path of filesUnder(base)) {
    let localPath = relative(base, path);
    if (localPath === "target" || localPath.startsWith(`target${sep}`)) continue;
    if (bundled && localPath === "Cargo.toml.template") localPath = "Cargo.toml";
    values.set(localPath, readFileSync(path));
  }
  return values;
}

function differs(left, right) {
  const keys = new Set([...left.keys(), ...right.keys()]);
  return [...keys].some(
    (key) => !left.has(key) || !right.has(key) || !left.get(key).equals(right.get(key)),
  );
}

if (existsSync(target)) {
  if (!differs(snapshot(source, true), snapshot(target))) {
    console.log(`Existing ${target} already matches the bundled anti-rust-slop assets.`);
    process.exit(0);
  }
  console.error(
    `Refusing to overwrite divergent existing destination ${target}. Review and migrate it explicitly.`,
  );
  process.exit(1);
}

if (dryRun) {
  console.log(`Would copy anti-rust-slop from ${source} to ${target}`);
  process.exit(0);
}

mkdirSync(dirname(target), { recursive: true });
cpSync(source, target, { recursive: true, errorOnExist: true, force: false });
renameSync(resolve(target, "Cargo.toml.template"), resolve(target, "Cargo.toml"));
console.log(`Copied anti-rust-slop to ${target}`);
console.log(
  `Run: cargo run --manifest-path ${targetArgument}/Cargo.toml -- check --manifest-path Cargo.toml --profile fast`,
);

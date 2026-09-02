#!/usr/bin/env node
import { existsSync, readFileSync } from "node:fs";
import { basename, dirname, extname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { spawnSync } from "node:child_process";

function die(message) {
  console.error(`sensitive-dsl validation failed: ${message}`);
  process.exit(1);
}

function run(command, args, options = {}) {
  const result = spawnSync(command, args, {
    cwd: options.cwd,
    input: options.input,
    encoding: "utf8",
    env: process.env,
    maxBuffer: 16 * 1024 * 1024,
  });
  if (result.error?.code === "ENOENT") die(`required validator '${command}' is not installed`);
  if (result.error) die(`${command} could not run: ${result.error.message}`);
  if (result.status !== 0) {
    process.stderr.write(result.stdout ?? "");
    process.stderr.write(result.stderr ?? "");
    die(`${command} exited with status ${result.status}`);
  }
  return result.stdout ?? "";
}

function globRegex(pattern) {
  let output = "^";
  for (let index = 0; index < pattern.length; index += 1) {
    const char = pattern[index];
    if (char === "*" && pattern[index + 1] === "*" && pattern[index + 2] === "/") {
      output += "(?:.*/)?";
      index += 2;
    } else if (char === "*" && pattern[index + 1] === "*") {
      output += ".*";
      index += 1;
    } else if (char === "*") {
      output += "[^/]*";
    } else if (char === "?") {
      output += "[^/]";
    } else {
      output += char.replace(/[\\^$.*+?()[\]{}|]/g, "\\$&");
    }
  }
  return new RegExp(`${output}$`);
}

function nearestContaining(start, marker, root) {
  let current = start;
  for (;;) {
    if (existsSync(join(current, marker))) return current;
    if (current === root) return null;
    const parent = dirname(current);
    if (parent === current) return null;
    current = parent;
  }
}

function unique(values) {
  return [...new Set(values)].sort();
}

const args = process.argv.slice(2);
let root = process.cwd();
let configPath = "config/sensitive-dsl-validation.json";
let all = false;
const requested = [];
for (let index = 0; index < args.length; index += 1) {
  if (args[index] === "--root") root = resolve(args[++index] ?? die("--root needs a path"));
  else if (args[index] === "--config") configPath = args[++index] ?? die("--config needs a path");
  else if (args[index] === "--all") all = true;
  else requested.push(args[index]);
}
root = resolve(root);
if (all && requested.length > 0) die("use either --all or explicit files, not both");

let files = requested;
if (all) {
  const listing = run("git", ["ls-files", "-z"], { cwd: root });
  files = listing.split("\0").filter(Boolean);
}
if (files.length === 0) die("no files supplied; use --all or pass repository-relative paths");

files = unique(files.map((file) => {
  const absolute = resolve(root, file);
  const rel = relative(root, absolute);
  if (isAbsolute(rel) || rel === ".." || rel.startsWith(`..${sep}`)) die(`path escapes repository: ${file}`);
  return rel.split(sep).join("/");
}).filter((file) => existsSync(join(root, file))));

const absoluteConfig = resolve(root, configPath);
const config = JSON.parse(readFileSync(absoluteConfig, "utf8"));
if (config.version !== 1) die(`unsupported policy version in ${configPath}`);

const makefiles = files.filter((file) => {
  const name = basename(file);
  return name === "Makefile" || name.startsWith("Makefile.") || extname(name) === ".mk";
});
const cmakefiles = files.filter((file) => basename(file) === "CMakeLists.txt" || extname(file) === ".cmake");
const terraformDirs = unique(files
  .filter((file) => [".tf", ".tfvars"].includes(extname(file)) || basename(file) === ".terraform.lock.hcl")
  .map((file) => dirname(file)));
const graphqlFiles = files.filter((file) => [".graphql", ".graphqls", ".gql"].includes(extname(file)));
const yamlFiles = files.filter((file) => [".yaml", ".yml"].includes(extname(file)));

for (const file of makefiles) run("checkmake", [file], { cwd: root });
for (const file of cmakefiles) run("cmake-lint", [file], { cwd: root });
for (const directory of terraformDirs) {
  run("terraform", ["fmt", "-check", "-recursive", "."], { cwd: join(root, directory) });
  run("terraform", ["init", "-backend=false", "-input=false", "-no-color"], { cwd: join(root, directory) });
  run("terraform", ["validate", "-no-color"], { cwd: join(root, directory) });
}

for (const file of graphqlFiles) {
  const mappings = config.graphql?.mappings ?? [];
  const isMappedSchema = mappings.some((entry) => entry.schema === file);
  if (extname(file) === ".graphqls" || isMappedSchema) {
    run("hsm-graphql-validate", ["schema", file], { cwd: root });
    continue;
  }
  const mapping = mappings.find((entry) =>
    (entry.documents ?? []).some((pattern) => globRegex(pattern).test(file)));
  if (!mapping?.schema) die(`GraphQL document ${file} has no schema mapping in ${configPath}`);
  const schema = resolve(root, mapping.schema);
  if (!existsSync(schema)) die(`GraphQL schema mapping for ${file} does not exist: ${mapping.schema}`);
  run("hsm-graphql-validate", ["document", mapping.schema, file], { cwd: root });
}

const chartRoots = unique(yamlFiles.map((file) => nearestContaining(dirname(join(root, file)), "Chart.yaml", root)).filter(Boolean));
const kustomizeRoots = unique(yamlFiles.map((file) => {
  const directory = dirname(join(root, file));
  return nearestContaining(directory, "kustomization.yaml", root)
    ?? nearestContaining(directory, "kustomization.yml", root)
    ?? nearestContaining(directory, "Kustomization", root);
}).filter(Boolean));
const schemaLocation = config.kubernetes?.schemaLocation;
const kubernetesVersion = config.kubernetes?.version;
if ((chartRoots.length > 0 || kustomizeRoots.length > 0) && (!schemaLocation || !kubernetesVersion)) {
  die(`Kubernetes policy in ${configPath} must pin version and schemaLocation`);
}
const kubeArgs = ["-strict", "-summary", "-kubernetes-version", kubernetesVersion, "-schema-location", schemaLocation];
for (const chart of chartRoots) {
  run("helm", ["lint", chart], { cwd: root });
  const rendered = run("helm", ["template", "hsm-ci", chart], { cwd: root });
  run("kubeconform", [...kubeArgs, "-"], { cwd: root, input: rendered });
}
for (const overlay of kustomizeRoots) {
  const rendered = run("kustomize", ["build", overlay], { cwd: root });
  run("kubeconform", [...kubeArgs, "-"], { cwd: root, input: rendered });
}
for (const file of yamlFiles) {
  const absolute = join(root, file);
  if (chartRoots.some((dir) => absolute === dir || absolute.startsWith(`${dir}${sep}`))) continue;
  if (kustomizeRoots.some((dir) => absolute === dir || absolute.startsWith(`${dir}${sep}`))) continue;
  const source = readFileSync(absolute, "utf8");
  if (/^apiVersion\s*:/m.test(source) && /^kind\s*:/m.test(source)) {
    if (!schemaLocation || !kubernetesVersion) die(`Kubernetes policy in ${configPath} must pin version and schemaLocation`);
    run("kubeconform", [...kubeArgs, file], { cwd: root });
  }
}

console.log(`Sensitive DSL validation passed (${makefiles.length} Make, ${cmakefiles.length} CMake, ${terraformDirs.length} Terraform roots, ${graphqlFiles.length} GraphQL, ${chartRoots.length} Helm, ${kustomizeRoots.length} Kustomize).`);

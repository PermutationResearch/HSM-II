#!/usr/bin/env node

import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { lstatSync, mkdirSync, readFileSync, readlinkSync, readdirSync, writeFileSync } from "node:fs";
import { basename, dirname, join, relative, resolve } from "node:path";

const REPOSITORY_ROOT = resolve(import.meta.dirname, "..");

function parseArgs(argv) {
  const options = {};
  for (let index = 0; index < argv.length; index += 1) {
    const key = argv[index];
    if (!["--app", "--output", "--metadata", "--version", "--timestamp"].includes(key)) throw new Error(`unknown option: ${key}`);
    const value = argv[++index];
    if (!value) throw new Error(`${key} requires a value`);
    options[key.slice(2)] = value;
  }
  if (!options.app || !options.output || !options.version) throw new Error("--app, --version, and --output are required");
  return options;
}

function sha256(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

function deterministicUuid(seed) {
  const hex = sha256(seed).slice(0, 32).split("");
  hex[12] = "5";
  hex[16] = ((Number.parseInt(hex[16], 16) & 0x3) | 0x8).toString(16);
  return `${hex.slice(0, 8).join("")}-${hex.slice(8, 12).join("")}-${hex.slice(12, 16).join("")}-${hex.slice(16, 20).join("")}-${hex.slice(20).join("")}`;
}

function requireTimestamp(value) {
  if (typeof value !== "string" || !/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d{3})?Z$/.test(value)) {
    throw new Error("--timestamp must be an RFC3339 UTC timestamp");
  }
  return value;
}

function cargoMetadata(metadataPath) {
  if (metadataPath) return JSON.parse(readFileSync(resolve(metadataPath), "utf8"));
  const manifests = [
    resolve(REPOSITORY_ROOT, "Cargo.toml"),
    resolve(REPOSITORY_ROOT, "external/company-os-desktop/Cargo.toml"),
  ];
  return {
    packages: manifests.flatMap((manifest) => JSON.parse(execFileSync(
      "cargo",
      ["metadata", "--locked", "--format-version", "1", "--manifest-path", manifest],
      { encoding: "utf8", env: { ...process.env, RUSTC_WRAPPER: "" } },
    )).packages ?? []),
  };
}

function appFiles(root) {
  const output = [];
  function visit(directory) {
    for (const name of readdirSync(directory).sort()) {
      const path = join(directory, name);
      const stat = lstatSync(path);
      const normalized = relative(root, path).split("/").join("/");
      if (stat.isDirectory()) visit(path);
      else if (stat.isSymbolicLink()) output.push({ path: normalized, kind: "symlink", target: readlinkSync(path) });
      else if (stat.isFile()) output.push({ path: normalized, kind: "file", bytes: stat.size, sha256: sha256(readFileSync(path)) });
      else throw new Error(`unsupported app entry: ${path}`);
    }
  }
  visit(root);
  return output;
}

export function buildSbom({ app, version, metadata, timestamp }) {
  const appRoot = resolve(app);
  const frozenTimestamp = requireTimestamp(timestamp);
  const packages = cargoMetadata(metadata).packages ?? [];
  const componentsByPurl = new Map(packages
    .map((pkg) => ({
      type: "library",
      "bom-ref": `pkg:cargo/${encodeURIComponent(pkg.name)}@${encodeURIComponent(pkg.version)}`,
      name: pkg.name,
      version: pkg.version,
      purl: `pkg:cargo/${encodeURIComponent(pkg.name)}@${encodeURIComponent(pkg.version)}`,
      ...(pkg.license ? { licenses: [{ expression: pkg.license }] } : {}),
    }))
    .map((component) => [component.purl, component]));
  const components = [...componentsByPurl.values()]
    .sort((left, right) => left.purl.localeCompare(right.purl));
  const files = appFiles(appRoot);
  const serialSeed = JSON.stringify({ version, timestamp: frozenTimestamp, components, files });
  return {
    bomFormat: "CycloneDX",
    specVersion: "1.5",
    serialNumber: `urn:uuid:${deterministicUuid(serialSeed)}`,
    version: 1,
    metadata: {
      timestamp: frozenTimestamp,
      component: {
        type: "application",
        "bom-ref": `pkg:generic/company-os-desktop@${encodeURIComponent(version)}?os=macos&arch=arm64`,
        name: "Company OS Desktop",
        version,
      },
      tools: [{ vendor: "HSM-II", name: "company-os-desktop-sbom", version: "1" }],
      properties: [{ name: "hsm:app-bundle", value: basename(appRoot) }],
    },
    components,
    properties: [{ name: "hsm:app-files", value: JSON.stringify(files) }],
  };
}

export function main(argv = process.argv.slice(2)) {
  const options = parseArgs(argv);
  const output = resolve(options.output);
  const sbom = buildSbom(options);
  mkdirSync(dirname(output), { recursive: true });
  writeFileSync(output, `${JSON.stringify(sbom, null, 2)}\n`, { mode: 0o644 });
  process.stdout.write(`${output}\n`);
}

if (import.meta.url === `file://${process.argv[1]}`) {
  try { main(); } catch (error) {
    process.stderr.write(`desktop SBOM: ${error instanceof Error ? error.message : String(error)}\n`);
    process.exitCode = 1;
  }
}

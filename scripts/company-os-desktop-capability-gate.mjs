#!/usr/bin/env node

import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import path from "node:path";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const manifestPath = path.join(root, "docs/company-os/supported-capabilities.json");
const manifest = JSON.parse(await readFile(manifestPath, "utf8"));

const allowed = new Set(["release-supported", "must-prove", "preview", "developer-only"]);
const ids = new Set();
const errors = [];

if (manifest.schemaVersion !== 1) errors.push("schemaVersion must be 1");
// ADR 0004: the Zeron-based company-os-desktop is the only customer shell.
if (manifest.canonicalShell !== "zeron") errors.push("canonicalShell must be zeron");
if (!Array.isArray(manifest.capabilities) || manifest.capabilities.length === 0) {
  errors.push("capabilities must be a non-empty array");
}

for (const capability of manifest.capabilities ?? []) {
  if (typeof capability.id !== "string" || !capability.id) errors.push("every capability needs an id");
  if (ids.has(capability.id)) errors.push(`duplicate capability id: ${capability.id}`);
  ids.add(capability.id);
  if (!allowed.has(capability.status)) errors.push(`${capability.id}: invalid status ${capability.status}`);
  if (capability.status === "release-supported" && (!capability.shellSurface || capability.evidence.length === 0)) {
    errors.push(`${capability.id}: release-supported requires a Zeron shell surface and evidence`);
  }
  if (capability.status === "developer-only" && capability.shellSurface) {
    errors.push(`${capability.id}: developer-only capability must not have a production shell surface`);
  }
}

if (errors.length) {
  console.error(JSON.stringify({ ok: false, errors }, null, 2));
  process.exit(2);
}

if (process.argv.includes("--validate-only")) {
  console.log(JSON.stringify({ ok: true, capabilities: manifest.capabilities.length }, null, 2));
  process.exit(0);
}

const blocking = manifest.capabilities.filter((capability) => capability.status === "must-prove");
const result = {
  ok: blocking.length === 0 && manifest.releaseGate === "ready",
  releaseGate: manifest.releaseGate,
  blocking: blocking.map(({ id, label }) => ({ id, label })),
};

console.log(JSON.stringify(result, null, 2));
if (!result.ok) process.exit(1);

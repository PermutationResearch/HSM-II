#!/usr/bin/env node
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";

const requiredTestIds = [
  "first-run-title",
  "create-company",
  "choose-model",
  "model-choice-openrouter",
  "model-choice-ollama",
  "model-choice-ui-only",
  "run-proof-demo",
  "success-checklist",
  "trust-summary",
  "latest-proof-output",
];

const route = "http://127.0.0.1:3050/workspace/start";
const outPath = resolve(process.cwd(), "runs/browser-harness/company-os-first-run-smoke.json");
const inputFlagIndex = process.argv.findIndex((arg) => arg === "--snapshot" || arg === "--domSnapshot");
const inputPath = inputFlagIndex >= 0 ? process.argv[inputFlagIndex + 1] : null;

if (!inputPath) {
  console.error("usage: node scripts/company-os-browser-harness-marker.mjs --snapshot <domSnapshot-or-json-file>");
  console.error("The snapshot must come from the real Browser harness domSnapshot flow for /workspace/start.");
  process.exit(2);
}

const raw = readFileSync(resolve(process.cwd(), inputPath), "utf8");
let result = null;
try {
  result = JSON.parse(raw);
} catch {
  result = null;
}
const counts = result && typeof result === "object" && result.results && typeof result.results === "object"
  ? result.results
  : null;
const missing = counts
  ? requiredTestIds.filter((id) => Number(counts[id] ?? 0) !== 1)
  : requiredTestIds.filter((id) => !raw.includes(id));
const routeSeen = counts ? result.url === route : raw.includes("/workspace/start");
const passed = missing.length === 0 && routeSeen;
const marker = {
  passed,
  route,
  generatedAt: new Date().toISOString(),
  source: "codex-in-app-browser-domSnapshot",
  testIds: requiredTestIds,
  missing,
};

mkdirSync(dirname(outPath), { recursive: true });
writeFileSync(outPath, `${JSON.stringify(marker, null, 2)}\n`);
console.log(JSON.stringify(marker, null, 2));
if (!passed) process.exit(1);

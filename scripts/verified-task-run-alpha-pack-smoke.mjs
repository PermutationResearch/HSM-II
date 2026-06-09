#!/usr/bin/env node
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";

const repo = resolve(import.meta.dirname, "..");
const packPath = resolve(repo, "config/verified-task-run-alpha-pack.json");
const outPath = resolve(repo, process.argv[2] ?? "runs/verified-task-run-alpha-pack.json");
const pack = JSON.parse(readFileSync(packPath, "utf8"));
const required = [
  "docs_edit",
  "repo_diagnosis",
  "browser_first_run_proof",
  "failed_command_recovery",
  "proposed_mutation_requires_approval",
];

const taskIds = new Set(pack.tasks?.map((task) => task.id));
const missing = required.filter((id) => !taskIds.has(id));
const passed = pack.schema === "company-os.verified-task-run-alpha-pack.v1" && missing.length === 0;
const evidence = {
  schema: "company-os.verified-task-run-alpha-pack-smoke.v1",
  passed,
  generatedAt: new Date().toISOString(),
  pack: "config/verified-task-run-alpha-pack.json",
  tasks: pack.tasks,
  missing,
};

mkdirSync(dirname(outPath), { recursive: true });
writeFileSync(outPath, `${JSON.stringify(evidence, null, 2)}\n`);
console.log(JSON.stringify(evidence, null, 2));
if (!passed) process.exit(1);

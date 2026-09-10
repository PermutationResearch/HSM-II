#!/usr/bin/env node

import { readFile, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import {
  buildCompleteSnapshot,
  loadSourceArtifacts,
  normalizeBenchmarkComparison,
  normalizeCargoMessages,
  normalizeTyGitLab,
} from "./lib/company-os-diagnostic-adapters.mjs";

function args(argv) {
  const values = new Map();
  for (let index = 0; index < argv.length; index += 2) {
    const key = argv[index];
    const value = argv[index + 1];
    if (!key?.startsWith("--") || value == null) throw new Error(`expected --key value, received ${key ?? "<end>"}`);
    values.set(key.slice(2), value);
  }
  return values;
}

function required(values, key) {
  const value = values.get(key)?.trim();
  if (!value) throw new Error(`--${key} is required`);
  return value;
}

async function main() {
  const values = args(process.argv.slice(2));
  const producer = required(values, "producer");
  const reportPath = resolve(required(values, "report"));
  const reportText = await readFile(reportPath, "utf8");
  const report = producer === "ty" || producer === "benchmark" ? JSON.parse(reportText) : reportText;
  const paths = producer === "ty"
    ? report.map((entry) => String(entry?.location?.path ?? ""))
    : producer === "benchmark"
      ? [required(values, "anchor-path")]
    : reportText.split(/\r?\n/).filter(Boolean).flatMap((line) => {
        const record = JSON.parse(line);
        return record?.reason === "compiler-message" ? (record.message?.spans ?? []).map((span) => String(span.file_name ?? "")) : [];
      });
  const artifacts = await loadSourceArtifacts(required(values, "source-root"), paths.filter(Boolean));
  const findings = producer === "ty"
    ? normalizeTyGitLab(report, artifacts)
    : producer === "cargo"
      ? normalizeCargoMessages(reportText, artifacts)
      : producer === "benchmark"
        ? normalizeBenchmarkComparison(report, artifacts, required(values, "anchor-path"))
        : (() => { throw new Error("--producer must be ty, cargo, or benchmark"); })();
  const snapshot = buildCompleteSnapshot({
    producer,
    producerVersion: values.get("producer-version"),
    package: values.get("package"),
    workspaceRef: required(values, "workspace-ref"),
    sourceRevision: required(values, "source-revision"),
    sourceDigest: required(values, "source-digest"),
    rawOutputRef: required(values, "raw-output-ref"),
    receiptRef: values.get("receipt-ref"),
    taskId: values.get("task-id"),
    agentRunId: values.get("agent-run-id"),
    observedAt: values.get("observed-at"),
    idempotencyKey: required(values, "idempotency-key"),
    artifacts,
    findings,
  });
  const output = `${JSON.stringify(snapshot, null, 2)}\n`;
  const outputPath = values.get("output");
  if (outputPath) await writeFile(resolve(outputPath), output, "utf8");
  else process.stdout.write(output);
}

main().catch((error) => {
  process.stderr.write(`company-os-diagnostics: ${error instanceof Error ? error.message : String(error)}\n`);
  process.exitCode = 1;
});

#!/usr/bin/env node

import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(scriptDir, "..");
const constitutionPath = path.join(root, "config/company-os-harness-constitution.json");

export function logicalLineCount(text) {
  if (text.length === 0) return 0;
  const lines = text.split(/\r?\n/);
  return lines.length - (lines.at(-1) === "" ? 1 : 0);
}

export function isInstructionPath(file, names) {
  return names.includes(path.posix.basename(file));
}

export function isReadingOrderRedirect(text) {
  return /(?:this file|purpose)[^\n]{0,120}\breading order\b/i.test(text)
    || /\bread\s+(?:the\s+)?[`*_]?(?:AGENTS\.md|CLAUDE\.md|SKILL\.md|\.cursorrules)[`*_]?\s+first\b/i.test(text);
}

export function evaluateInstructionBudget(baseline, currentFiles) {
  const errors = [];
  const currentEntries = Object.entries(currentFiles);
  const currentTotal = currentEntries.reduce((sum, [, lines]) => sum + lines, 0);
  for (const [file, lines] of currentEntries) {
    if (Object.hasOwn(baseline.files, file) && lines > baseline.files[file]) {
      errors.push(`${file}: ${lines} lines exceeds frozen ceiling ${baseline.files[file]}`);
    }
  }
  if (currentTotal > baseline.total_lines) {
    errors.push(`instruction total ${currentTotal} exceeds frozen total ${baseline.total_lines}`);
  }
  return { errors, currentTotal };
}

function instructionFileMap(names) {
  const raw = execFileSync(
    "git",
    ["ls-files", "--cached", "--others", "--exclude-standard", "-z"],
    { cwd: root },
  ).toString("utf8");
  const files = raw
    .split("\0")
    .filter(Boolean)
    .filter((file) => isInstructionPath(file, names))
    .filter((file) => fs.existsSync(path.join(root, file)))
    .sort();
  return Object.fromEntries(
    files.map((file) => [file, logicalLineCount(fs.readFileSync(path.join(root, file), "utf8"))]),
  );
}

function sha256(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

function writeBaseline(config) {
  const files = instructionFileMap(config.instruction_freeze.file_names);
  const baseline = {
    schema: "company-os.instruction-line-baseline.v1",
    adopted_at: new Date().toISOString(),
    total_lines: Object.values(files).reduce((sum, count) => sum + count, 0),
    files,
  };
  const destination = path.join(root, config.instruction_freeze.baseline);
  fs.writeFileSync(destination, `${JSON.stringify(baseline, null, 2)}\n`);
  return destination;
}

function verify() {
  const config = JSON.parse(fs.readFileSync(constitutionPath, "utf8"));
  const errors = [];
  if (config.max_model_visible_tools !== 40) {
    errors.push("max_model_visible_tools must remain exactly 40");
  }
  if (config.max_subagent_spawn_depth !== 1) {
    errors.push("max_subagent_spawn_depth must remain exactly 1");
  }
  const benchmark = config.change_admission?.benchmark;
  const requiredBenchmarkPolicy = {
    required_status_check: "benchmark",
    paired_fail_threshold: 0.1,
    historical_cliff_threshold: 0.25,
    minimum_samples: 20,
    maximum_coefficient_of_variation: 0.15,
    threshold_authority: "operator_signed_decision",
    agents_may_not: [
      "delete_workflow",
      "raise_threshold",
      "make_check_optional",
      "rewrite_baseline_after_failed_candidate",
    ],
  };
  if (JSON.stringify(benchmark) !== JSON.stringify(requiredBenchmarkPolicy)) {
    errors.push("change_admission.benchmark must preserve the sealed benchmark admission policy");
  }
  for (const file of [
    ".github/workflows/benchmark.yml",
    "bench/baseline.json",
    "scripts/run_bench.py",
    "scripts/compare_bench.py",
  ]) {
    if (!fs.existsSync(path.join(root, file))) {
      errors.push(`benchmark admission asset is missing: ${file}`);
    }
  }

  const effective = config.maintainability.effective_configuration;
  if (effective.length > config.maintainability.max_effective_configuration_files) {
    errors.push(`effective configuration has ${effective.length} files; ceiling is ${config.maintainability.max_effective_configuration_files}`);
  }
  let effectiveBytes = 0;
  const manifest = [];
  for (const file of effective) {
    const absolute = path.join(root, file);
    if (!fs.existsSync(absolute)) {
      errors.push(`effective configuration is missing ${file}`);
      continue;
    }
    const bytes = fs.readFileSync(absolute);
    effectiveBytes += bytes.length;
    manifest.push({ file, bytes: bytes.length, sha256: sha256(bytes) });
  }
  if (effectiveBytes > config.maintainability.max_effective_configuration_bytes) {
    errors.push(`effective configuration is ${effectiveBytes} bytes; ceiling is ${config.maintainability.max_effective_configuration_bytes}`);
  }

  const currentFiles = instructionFileMap(config.instruction_freeze.file_names);
  const baselinePath = path.join(root, config.instruction_freeze.baseline);
  if (!fs.existsSync(baselinePath)) {
    errors.push(`instruction baseline is missing: ${config.instruction_freeze.baseline}`);
  } else {
    const baseline = JSON.parse(fs.readFileSync(baselinePath, "utf8"));
    errors.push(...evaluateInstructionBudget(baseline, currentFiles).errors);
  }
  if (config.instruction_freeze.prohibit_reading_order_redirects) {
    for (const file of Object.keys(currentFiles)) {
      const text = fs.readFileSync(path.join(root, file), "utf8");
      if (isReadingOrderRedirect(text)) {
        errors.push(`${file}: prohibited instruction reading-order redirect`);
      }
    }
  }

  const result = {
    schema: "company-os.harness-constitution-check.v1",
    ok: errors.length === 0,
    tool_ceiling: config.max_model_visible_tools,
    subagent_spawn_depth: config.max_subagent_spawn_depth,
    benchmark_admission: benchmark ?? null,
    effective_configuration: {
      files: manifest,
      total_files: manifest.length,
      total_bytes: effectiveBytes,
    },
    instruction_files: Object.keys(currentFiles).length,
    errors,
  };
  process.stdout.write(`${JSON.stringify(result, null, 2)}\n`);
  if (errors.length) process.exitCode = 1;
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const config = JSON.parse(fs.readFileSync(constitutionPath, "utf8"));
  if (process.argv.includes("--write-baseline")) {
    process.stdout.write(`${writeBaseline(config)}\n`);
  } else {
    verify();
  }
}

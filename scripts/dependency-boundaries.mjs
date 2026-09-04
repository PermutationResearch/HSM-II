#!/usr/bin/env node

// Enforce dependency direction and compatibility-wrapper migration seams.

import { createHash } from "node:crypto";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";

const ROOT = resolve(process.cwd());
const CONFIG_PATH = "config/company-os-dependency-boundaries.v1.json";
const REGISTRY_PATH = "config/company-os-command-registry.v1.json";

function sourceFiles(root) {
  if (!existsSync(root)) return [];
  const entries = readdirSync(root, { withFileTypes: true });
  const files = [];
  for (const entry of entries) {
    if (["node_modules", "dist", "target", ".git"].includes(entry.name)) continue;
    const path = join(root, entry.name);
    if (entry.isDirectory()) files.push(...sourceFiles(path));
    else if (/\.(rs|ts|tsx|js|mjs|py)$/.test(entry.name)) files.push(path);
  }
  return files.sort();
}

function isTestPath(path) {
  return /(?:^|[/\\])(?:tests?|e2e|fixtures)(?:[/\\]|$)|(?:\.test|\.spec|_tests?)\./i.test(path);
}

function importLines(text) {
  return text
    .split("\n")
    .map((line, index) => ({ line, lineNumber: index + 1 }))
    .filter(({ line }) =>
      /^\s*(?:pub\s+)?use\b|^\s*(?:import|export)\b|\brequire\s*\(/.test(line),
    );
}

function digestFile(path) {
  return createHash("sha256").update(readFileSync(path)).digest("hex");
}

function addFailure(failures, rule, path, lineNumber, message) {
  failures.push({
    rule,
    path: relative(ROOT, path).split("\\").join("/"),
    ...(lineNumber ? { line: lineNumber } : {}),
    message,
  });
}

function capabilityPackage(path, root) {
  const normalized = relative(root, path).split("\\").join("/");
  const match = normalized.match(/^(crates|services)\/([^/]+)/);
  return match ? `${match[1]}/${match[2]}` : null;
}

export function checkDependencyBoundaries({ root = ROOT, registry, config }) {
  const failures = [];
  const warnings = [];
  const repoRoot = resolve(root);

  for (const rule of config.domain_import_rules ?? []) {
    for (const path of sourceFiles(join(repoRoot, rule.root))) {
      for (const { line, lineNumber } of importLines(readFileSync(path, "utf8"))) {
        const forbidden = (rule.forbidden_imports ?? []).find((token) => line.includes(token));
        if (forbidden) addFailure(failures, rule.name, path, lineNumber, `domain import includes adapter ${forbidden}`);
      }
    }
  }

  for (const rule of config.public_import_rules ?? []) {
    for (const path of sourceFiles(join(repoRoot, rule.root))) {
      for (const { line, lineNumber } of importLines(readFileSync(path, "utf8"))) {
        if (!line.includes(rule.import_prefix)) continue;
        if (!(rule.allowed_prefixes ?? []).some((allowed) => line.includes(allowed))) {
          addFailure(failures, rule.name, path, lineNumber, `import crosses the public seam: ${line.trim()}`);
        }
      }
    }
  }

  for (const rootPath of config.production_roots ?? []) {
    for (const path of sourceFiles(join(repoRoot, rootPath))) {
      if (isTestPath(path)) continue;
      for (const { line, lineNumber } of importLines(readFileSync(path, "utf8"))) {
        if (/(::tests?(?:::|\b)|::test_support\b|[/\\](?:tests?|e2e|fixtures)[/\\]|(?:\.test|\.spec)(?:[.'"]|$))/i.test(line)) {
          addFailure(
            failures,
            "production-does-not-import-test-code",
            path,
            lineNumber,
            "production import references test/e2e/fixture code",
          );
        }
      }
    }
  }

  for (const rootPath of config.capability_roots ?? []) {
    for (const path of sourceFiles(join(repoRoot, rootPath))) {
      const sourcePackage = capabilityPackage(path, repoRoot);
      if (!sourcePackage) continue;
      for (const { line, lineNumber } of importLines(readFileSync(path, "utf8"))) {
        const direct = line.match(/\b((?:crates|services)\/[^/\s'"]+\/src\/[^'"\s;]+)/);
        if (direct && !direct[1].startsWith(`${sourcePackage}/`)) {
          addFailure(
            failures,
            "capability-public-seams-only",
            path,
            lineNumber,
            `import deep-links another capability: ${direct[1]}`,
          );
          continue;
        }
        const specifier = line.match(/["']([^"']+)["']/)?.[1];
        if (!specifier?.startsWith(".")) continue;
        const target = resolve(dirname(path), specifier);
        const targetPackage = capabilityPackage(target, repoRoot);
        const targetRelative = relative(repoRoot, target).split("\\").join("/");
        if (
          targetPackage
          && targetPackage !== sourcePackage
          && targetRelative.startsWith(`${targetPackage}/src/`)
        ) {
          addFailure(
            failures,
            "capability-public-seams-only",
            path,
            lineNumber,
            `relative import deep-links ${targetPackage} internals`,
          );
        }
      }
    }
  }

  const wrappers = new Map(
    (registry.commands ?? [])
      .filter((command) => command.classification === "compatibility-wrapper")
      .map((command) => [command.path, command]),
  );
  const frozen = new Map((config.frozen_legacy_wrappers ?? []).map((wrapper) => [wrapper.path, wrapper]));
  const typedMarkers = config.typed_wrapper_markers ?? {};
  for (const [path, command] of wrappers) {
    const absolute = join(repoRoot, path);
    if (!existsSync(absolute)) {
      addFailure(failures, "wrapper-path", absolute, null, "registered compatibility wrapper is missing");
      continue;
    }
    if (typedMarkers[path]) {
      const source = readFileSync(absolute, "utf8");
      for (const marker of typedMarkers[path]) {
        if (!source.includes(marker)) {
          addFailure(failures, "wrapper-dispatch-only", absolute, null, `typed wrapper lacks dispatcher marker ${marker}`);
        }
      }
      const lineBudget = config.typed_wrapper_line_budgets?.[path];
      const lineCount = source.trimEnd().split("\n").length;
      if (lineBudget && lineCount > lineBudget) {
        addFailure(
          failures,
          "wrapper-dispatch-only",
          absolute,
          null,
          `typed wrapper grew to ${lineCount} lines; launcher budget is ${lineBudget}`,
        );
      }
      continue;
    }
    const frozenWrapper = frozen.get(path);
    if (!frozenWrapper) {
      addFailure(
        failures,
        "wrapper-dispatch-only",
        absolute,
        null,
        "compatibility wrapper is neither typed-dispatch nor explicitly frozen",
      );
      continue;
    }
    const actual = digestFile(absolute);
    if (actual !== frozenWrapper.sha256) {
      addFailure(
        failures,
        "frozen-wrapper-drift",
        absolute,
        null,
        `legacy wrapper changed without a reviewed migration; expected ${frozenWrapper.sha256}, got ${actual}`,
      );
    } else {
      warnings.push({ path, reason: frozenWrapper.reason });
    }
    if (command.migration?.status === "typed-implementation") {
      addFailure(failures, "wrapper-migration", absolute, null, "typed implementation is missing a dispatcher marker");
    }
  }

  return { failures, warnings };
}

function main() {
  const config = JSON.parse(readFileSync(resolve(ROOT, CONFIG_PATH), "utf8"));
  const registry = JSON.parse(readFileSync(resolve(ROOT, REGISTRY_PATH), "utf8"));
  const result = checkDependencyBoundaries({ root: ROOT, registry, config });
  console.log(JSON.stringify({
    schema: "hsm.company_os.dependency_boundary_report.v1",
    failures: result.failures,
    frozen_wrapper_warnings: result.warnings,
  }, null, 2));
  if (result.failures.length > 0) process.exitCode = 1;
}

if (import.meta.url === `file://${process.argv[1]}`) main();

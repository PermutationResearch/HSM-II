#!/usr/bin/env node

import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join, resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const defaultCatalogPath = join(root, "docs/company-os/REASON_CODE_CATALOG.v1.json");
const CODE_PATTERN = /^[a-z][a-z0-9_]*:?$/;
const FORBIDDEN_LABELS = new Set(["run_id", "task_id", "company_id", "principal", "reason"]);

function balanced(source, start, open = "{", close = "}") {
  let depth = 0;
  let string = false;
  let escaped = false;
  for (let index = start; index < source.length; index += 1) {
    const character = source[index];
    if (string) {
      if (escaped) escaped = false;
      else if (character === "\\") escaped = true;
      else if (character === '"') string = false;
      continue;
    }
    if (character === '"') string = true;
    else if (character === open) depth += 1;
    else if (character === close && --depth === 0) return source.slice(start, index + 1);
  }
  return "";
}

function production(source) {
  const pattern = /#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{/g;
  let output = "";
  let cursor = 0;
  for (const match of source.matchAll(pattern)) {
    const bodyStart = source.indexOf("{", match.index);
    const body = balanced(source, bodyStart);
    if (!body) continue;
    output += source.slice(cursor, match.index);
    output += "\n".repeat((source.slice(match.index, bodyStart + body.length).match(/\n/g) ?? []).length);
    cursor = bodyStart + body.length;
  }
  return output + source.slice(cursor);
}

function line(source, offset) {
  return source.slice(0, offset).split("\n").length;
}

function extract(contract, sourcePath, raw) {
  const source = production(raw);
  const found = [];
  const add = (code, offset) => found.push({ contract: contract.name, source: sourcePath, code, line: line(source, offset) });
  const matches = (pattern) => {
    for (const match of source.matchAll(pattern)) add(match[1], match.index);
  };

  if (contract.kind === "rust_reason_code_assignments") {
    for (const assignment of source.matchAll(/\breason_code\s*[:=]/g)) {
      const statementEnd = source.indexOf(";", assignment.index);
      const statement = source.slice(assignment.index, statementEnd < 0 ? source.length : statementEnd);
      for (const literal of statement.matchAll(/"([a-z][a-z0-9_]*:?)(?:\{[^"{}]*\})?"/g)) {
        add(literal[1], assignment.index + literal.index);
      }
    }
  } else if (contract.kind === "rust_return_error_literals") {
    const start = source.search(new RegExp(`(?:async\\s+)?fn\\s+${contract.function}\\s*\\(`));
    const bodyStart = start < 0 ? -1 : source.indexOf("{", start);
    const body = bodyStart < 0 ? "" : balanced(source, bodyStart);
    for (const match of body.matchAll(/\breturn\s+Err\(\s*"([a-z][a-z0-9_]*)"/g)) {
      add(match[1], bodyStart + match.index);
    }
  } else if (contract.kind === "rust_named_call_string_arguments") {
    const calls = (contract.calls ?? []).map((call) => call.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
    matches(new RegExp(`\\b(?:${calls.join("|")})\\s*\\([^)]*?"([a-z][a-z0-9_]*)"[^)]*\\)`, "gs"));
  } else if (contract.kind === "rust_then_some_literals") {
    matches(/\bthen_some\(\s*"([a-z][a-z0-9_]*)"\s*\)/g);
  } else if (contract.kind === "rust_named_constant") {
    matches(new RegExp(`(?:pub\\s+)?const\\s+${contract.constant}\\s*:\\s*&str\\s*=\\s*"([a-z][a-z0-9_]*)"`, "g"));
  } else if (contract.kind === "source_literal_with_context") {
    const offset = source.indexOf(contract.literal);
    if (offset >= 0 && source.includes(contract.context)) add(contract.literal, offset);
  } else {
    throw new Error(`unsupported emitter contract kind: ${contract.kind}`);
  }
  return found;
}

function entryFor(catalog, code) {
  return (catalog.codes ?? []).find((entry) => entry.match === "prefix"
    ? code.startsWith(entry.code)
    : code === entry.code);
}

export function validateCatalog(catalog) {
  const errors = [];
  if (catalog?.schema !== "hsm.company-os.reason-code-catalog.v1") errors.push(`unexpected schema: ${catalog?.schema}`);
  if (catalog?.version !== 1) errors.push(`unsupported version: ${catalog?.version}`);
  const contracts = catalog?.emitter_contracts ?? [];
  const names = new Set();
  for (const contract of contracts) {
    if (!contract.name || names.has(contract.name)) errors.push(`duplicate emitter contract: ${contract.name}`);
    names.add(contract.name);
    if (!Array.isArray(contract.sources) || contract.sources.length === 0) errors.push(`no sources: ${contract.name}`);
  }
  const keys = new Set();
  for (const entry of catalog?.codes ?? []) {
    if (!CODE_PATTERN.test(entry.code ?? "")) errors.push(`invalid code: ${entry.code}`);
    if (!(entry.match === "exact" || entry.match === "prefix")) errors.push(`invalid match: ${entry.code}`);
    const key = `${entry.match}:${entry.code}`;
    if (keys.has(key)) errors.push(`duplicate code: ${entry.code}`);
    keys.add(key);
    for (const field of ["meaning", "emitter", "owner", "remediation"]) {
      if (typeof entry[field] !== "string" || entry[field].trim() === "") errors.push(`${entry.code} has no ${field}`);
    }
    if (typeof entry.retryable !== "boolean") errors.push(`${entry.code} has no retryable boolean`);
    if (!names.has(entry.emitter)) errors.push(`${entry.code} references unknown emitter ${entry.emitter}`);
  }
  for (const series of catalog?.metric_contract?.series ?? []) {
    const labels = series.labels ?? [];
    if (new Set(labels).size !== labels.length) errors.push(`${series.name} repeats a label`);
    for (const label of labels) if (FORBIDDEN_LABELS.has(label)) errors.push(`${series.name} uses forbidden label ${label}`);
  }
  return errors;
}

export function audit({ catalog, repositoryRoot = root, sourceOverrides = {} }) {
  const errors = validateCatalog(catalog);
  const occurrences = [];
  const contractCounts = new Map();
  for (const contract of catalog.emitter_contracts ?? []) {
    contractCounts.set(contract.name, 0);
    for (const sourcePath of contract.sources ?? []) {
      let source;
      try {
        source = sourceOverrides[sourcePath] ?? readFileSync(join(repositoryRoot, sourcePath), "utf8");
      } catch (error) {
        errors.push(`unreadable emitter source ${sourcePath}: ${error.message}`);
        continue;
      }
      let found;
      try {
        found = extract(contract, sourcePath, source);
      } catch (error) {
        errors.push(`${contract.name}: ${error.message}`);
        continue;
      }
      occurrences.push(...found);
      contractCounts.set(contract.name, contractCounts.get(contract.name) + found.length);
    }
  }
  const seen = new Set();
  for (const found of occurrences) {
    const entry = entryFor(catalog, found.code);
    if (!entry) {
      errors.push(`${found.source}:${found.line} emits unknown code ${found.code} via ${found.contract}`);
      continue;
    }
    if (entry.emitter !== found.contract) errors.push(`${found.code} emitted by ${found.contract}, catalog says ${entry.emitter}`);
    seen.add(`${entry.match}:${entry.code}`);
  }
  for (const contract of catalog.emitter_contracts ?? []) {
    if (contractCounts.get(contract.name) === 0) errors.push(`emitter has no observed value: ${contract.name}`);
  }
  for (const entry of catalog.codes ?? []) {
    if (!seen.has(`${entry.match}:${entry.code}`)) errors.push(`catalog code is not emitted: ${entry.code}`);
  }
  return {
    schema: "hsm.company-os.reason-code-audit.v1",
    ok: errors.length === 0,
    catalog: { codeCount: catalog.codes?.length ?? 0, emitterContractCount: catalog.emitter_contracts?.length ?? 0 },
    observed: { occurrenceCount: occurrences.length, uniqueCodeCount: new Set(occurrences.map((item) => item.code)).size, byContract: Object.fromEntries(contractCounts) },
    errors,
    occurrences,
  };
}

export function loadCatalog(catalogPath = defaultCatalogPath) {
  return JSON.parse(readFileSync(catalogPath, "utf8"));
}

export function auditRepository(catalogPath = defaultCatalogPath, repositoryRoot = root) {
  return audit({ catalog: loadCatalog(catalogPath), repositoryRoot });
}

function main() {
  const report = auditRepository(process.argv.includes("--catalog")
    ? process.argv[process.argv.indexOf("--catalog") + 1]
    : defaultCatalogPath);
  if (process.argv.includes("--json")) console.log(JSON.stringify(report, null, 2));
  else console.log(`${report.ok ? "PASS" : "FAIL"}: ${report.observed.uniqueCodeCount} unique codes, ${report.observed.occurrenceCount} observations`);
  if (!report.ok) {
    for (const error of report.errors) console.error(`reason-code-catalog: ${error}`);
    process.exitCode = 1;
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main();

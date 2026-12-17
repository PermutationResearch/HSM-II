#!/usr/bin/env node
// Supply-chain admission gate: every known vulnerability in the Rust lockfile
// (cargo audit) and the Console's production npm dependencies (Bun audit) must
// be either fixed or covered by an unexpired, owned exception in
// config/company-os-vulnerability-exceptions.v1.json. An expired exception is a
// failure, so a waiver cannot quietly become permanent.
//
// Usage:
//   node scripts/company-os-supply-chain-gate.mjs --cargo-audit cargo.json --bun-audit bun.json [--now RFC3339] [--write-evidence DIR]

import { readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const EXCEPTIONS_PATH = "config/company-os-vulnerability-exceptions.v1.json";
const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");

function record(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function nonempty(value) {
  return typeof value === "string" && value.trim().length > 0;
}

export function cargoFindings(report) {
  const { list, count } = report?.vulnerabilities ?? {};
  if (
    report?.error ||
    !Array.isArray(list) ||
    count !== list.length ||
    list.some(
      (item) => ![item?.advisory?.id, item?.package?.name, item?.package?.version].every(nonempty),
    )
  ) {
    throw new Error("Invalid cargo audit report");
  }
  return list.map((item) => ({
    ecosystem: "cargo",
    id: item.advisory.id,
    package: item.package.name,
    version: item.package.version,
    severity: item.advisory.cvss ? "scored" : "unscored",
    title: item.advisory.title,
    patched: item.versions?.patched ?? [],
  }));
}

export function bunFindings(report) {
  if (!record(report)) throw new Error("Invalid Bun audit report");
  return Object.entries(report).flatMap(([name, advisories]) => {
    if (!name || !Array.isArray(advisories) || !advisories.length) {
      throw new Error("Invalid Bun audit entry");
    }
    return advisories.map((adv) => {
      if (![adv?.url, adv?.severity, adv?.title, adv?.vulnerable_versions].every(nonempty)) {
        throw new Error("Incomplete Bun advisory");
      }
      return {
        ecosystem: "npm",
        id: adv.url.split("/").pop(),
        package: name,
        version: adv.vulnerable_versions,
        severity: adv.severity,
        title: adv.title,
        patched: [],
      };
    });
  });
}

export function npmFindings(report) {
  if (
    report?.error ||
    !record(report?.vulnerabilities) ||
    (report.metadata?.vulnerabilities?.total > 0 && !Object.keys(report.vulnerabilities).length)
  ) {
    throw new Error("Invalid npm audit report");
  }
  const out = [];
  for (const [name, vuln] of Object.entries(report.vulnerabilities)) {
    if (!Array.isArray(vuln?.via) || !nonempty(vuln.severity))
      throw new Error("Invalid npm advisory");
    const advisories = (vuln.via ?? []).filter((v) => typeof v === "object" && v.url);
    if (advisories.length === 0) {
      out.push({
        ecosystem: "npm",
        id: `npm:${name}`,
        package: name,
        version: vuln.range,
        severity: vuln.severity,
        title: `transitive via ${(vuln.via ?? []).join(", ")}`,
        patched: vuln.fixAvailable ? ["fix available"] : [],
      });
      continue;
    }
    for (const adv of advisories) {
      out.push({
        ecosystem: "npm",
        id: adv.url.split("/").pop(),
        package: name,
        version: vuln.range,
        severity: adv.severity ?? vuln.severity,
        title: adv.title,
        patched: vuln.fixAvailable ? ["fix available"] : [],
      });
    }
  }
  return out;
}

export function evaluate({ findings, exceptions, now }) {
  const nowMs = Date.parse(now);
  if (!Number.isFinite(nowMs)) throw new Error("Invalid gate timestamp");
  const byKey = new Map(exceptions.map((e) => [`${e.ecosystem}:${e.id}:${e.package}`, e]));
  const result = { covered: [], expired: [], unexcepted: [], unused_exceptions: [] };
  const used = new Set();
  for (const f of findings) {
    const key = `${f.ecosystem}:${f.id}:${f.package}`;
    const exception = byKey.get(key);
    if (!exception) {
      result.unexcepted.push(f);
      continue;
    }
    used.add(key);
    if (
      ![exception.owner, exception.justification, exception.expires_at].every(nonempty) ||
      !Number.isFinite(Date.parse(exception.expires_at))
    ) {
      result.unexcepted.push({
        ...f,
        reason: "exception missing valid owner, justification, or expiry",
      });
      continue;
    }
    if (Date.parse(exception.expires_at) <= nowMs) {
      result.expired.push({ ...f, expires_at: exception.expires_at });
      continue;
    }
    result.covered.push({ ...f, expires_at: exception.expires_at, owner: exception.owner });
  }
  for (const [key, e] of byKey) if (!used.has(key)) result.unused_exceptions.push(e);
  result.verdict = result.expired.length === 0 && result.unexcepted.length === 0 ? "pass" : "fail";
  return result;
}

function parseArgs(argv) {
  const o = { cargo: null, npm: null, now: new Date().toISOString(), writeEvidence: null };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "--cargo-audit") o.cargo = argv[++i];
    else if (a === "--npm-audit") o.npm = argv[++i];
    else if (a === "--bun-audit") o.bun = argv[++i];
    else if (a === "--now") o.now = argv[++i];
    else if (a === "--write-evidence") o.writeEvidence = argv[++i];
    else {
      process.stderr.write(`supply-chain gate: unknown argument ${a}\n`);
      process.exit(1);
    }
  }
  if (!o.cargo || !!o.npm === !!o.bun)
    throw new Error("Supply --cargo-audit and exactly one of --bun-audit or --npm-audit");
  return o;
}

export function main(argv = process.argv.slice(2)) {
  const o = parseArgs(argv);
  const cargo = JSON.parse(readFileSync(resolve(o.cargo), "utf8"));
  const npm = JSON.parse(readFileSync(resolve(o.bun ?? o.npm), "utf8"));
  const exceptions = JSON.parse(readFileSync(resolve(root, EXCEPTIONS_PATH), "utf8")).exceptions;
  const consoleFindings = o.bun ? bunFindings(npm) : npmFindings(npm);
  const findings = [...cargoFindings(cargo), ...consoleFindings];
  const result = evaluate({ findings, exceptions, now: o.now });
  const evidence = {
    schema: "hsm.company_os.supply_chain_gate.v1",
    generated_at: o.now,
    release_authority: "none",
    inputs: {
      cargo_audit_vulnerabilities: cargo.vulnerabilities.count,
      cargo_audit_warnings: Object.fromEntries(
        Object.entries(cargo?.warnings ?? {}).map(([k, v]) => [k, v.length]),
      ),
      npm_audit: o.bun
        ? { source: "bun", total: consoleFindings.length }
        : (npm?.metadata?.vulnerabilities ?? {}),
    },
    summary: {
      findings: findings.length,
      covered: result.covered.length,
      expired: result.expired.length,
      unexcepted: result.unexcepted.length,
      unused_exceptions: result.unused_exceptions.length,
      verdict: result.verdict,
    },
    ...result,
  };
  if (o.writeEvidence) {
    mkdirSync(resolve(root, o.writeEvidence), { recursive: true });
    const path = resolve(
      root,
      o.writeEvidence,
      `${o.now.replace(/[:.]/g, "-")}-supply-chain-gate.json`,
    );
    writeFileSync(path, `${JSON.stringify(evidence, null, 2)}\n`);
    process.stdout.write(`wrote ${path}\n`);
  }
  process.stdout.write(`${JSON.stringify(evidence.summary)}\n`);
  for (const f of result.unexcepted)
    process.stdout.write(
      `  unexcepted: ${f.ecosystem} ${f.id} ${f.package}@${f.version} ${f.title}\n`,
    );
  for (const f of result.expired)
    process.stdout.write(
      `  expired:    ${f.ecosystem} ${f.id} ${f.package} (expired ${f.expires_at})\n`,
    );
  if (result.verdict !== "pass") process.exit(2);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main();

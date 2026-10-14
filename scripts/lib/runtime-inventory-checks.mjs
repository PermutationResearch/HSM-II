import { createRequire } from "node:module";
import { basename, relative, resolve } from "node:path";
import { rustSourceCode } from "./legacy-personal-agent-edges.mjs";

export function cargoBinaryTargets(packages, root) {
  return packages.flatMap((entry) => entry.targets
    .filter((target) => target.kind.includes("bin"))
    .map((target) => ({
      package: entry.name,
      cargo_target: target.name,
      source_path: relative(root, resolve(target.src_path)),
      file: basename(target.src_path),
    })));
}

const identity = (row) => `${row.package}::${row.cargo_target}`;

export function binaryCatalogFailures(packages, catalog, root) {
  const targets = cargoBinaryTargets(packages, root);
  const actual = new Map(targets.map((row) => [identity(row), row]));
  const rows = catalog.binaries ?? [];
  const seen = new Set();
  const failures = [];
  if (actual.size !== targets.length) failures.push("Cargo binary package-target identities collide");
  if (catalog.binary_count !== rows.length) failures.push("binary_count does not match catalog rows");
  for (const row of rows) {
    if (!row.package || !row.cargo_target || !row.source_path) {
      failures.push(`catalog binary lacks package, cargo_target or source_path: ${row.file}`);
      continue;
    }
    const key = identity(row);
    if (seen.has(key)) failures.push(`duplicate binary catalog identity: ${key}`);
    seen.add(key);
    const target = actual.get(key);
    if (!target) failures.push(`catalog binary absent from Cargo metadata: ${key}`);
    else if (row.source_path !== target.source_path || row.file !== target.file) {
      failures.push(`catalog source path differs from Cargo target: ${key}; expected ${target.source_path}`);
    }
  }
  for (const key of actual.keys()) if (!seen.has(key)) failures.push(`Cargo binary missing from catalog: ${key}`);
  return failures;
}

export function findSourceCoupling(source, patterns) {
  const code = rustSourceCode(source);
  return patterns.find((pattern) => pattern.test(code));
}

const requireFromConsole = createRequire(new URL("../../web/company-console/package.json", import.meta.url));
let typescript;

export function hasCompanyHttpClient(source) {
  typescript ??= requireFromConsole("typescript");
  const file = typescript.createSourceFile("route.ts", source, typescript.ScriptTarget.Latest, true, typescript.ScriptKind.TS);
  let found = false;
  const visit = (node) => {
    if (typescript.isCallExpression(node)
      && typescript.isIdentifier(node.expression)
      && node.expression.text === "fetch"
      && node.arguments.length >= 1) found = true;
    if (!found) typescript.forEachChild(node, visit);
  };
  visit(file);
  return found;
}

const companyDomainDependencies = new Map([
  // Domain pilot mapping uses the pure solver (decision-engine.md), while
  // pack/company-op contracts share envelopes below both core and HTTP.
  ["company-os-core", ["anyhow", "chrono", "company-os-decision-engine", "hsm-api-contract", "serde", "serde_json", "sha2", "sqlx", "uuid"]],
  // decision_episodes.rs owns transport clock/identity request contracts.
  ["company-os-api", ["chrono", "company-os-core", "hsm-api-contract", "serde", "serde_json", "uuid"]],
  // The downward solver edge must stay pure: no database, I/O or product layer.
  ["company-os-decision-engine", ["serde", "serde_json", "sha2"]],
]);

export function companyDomainDependencyFailures(packages) {
  const failures = [];
  for (const [name, expected] of companyDomainDependencies) {
    const entry = packages.find((candidate) => candidate.name === name);
    if (!entry) {
      failures.push(`${name} package is missing from Cargo metadata`);
      continue;
    }
    const actual = entry.dependencies.filter((dependency) => dependency.kind === null)
      .map((dependency) => dependency.name).sort();
    if (JSON.stringify(actual) !== JSON.stringify(expected.toSorted())) {
      failures.push(`${name} direct dependencies changed: expected ${expected.toSorted().join(", ")}; got ${actual.join(", ")}`);
    }
  }
  return failures;
}

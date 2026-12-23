import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";

import { audit, validateCatalog } from "./company-os-reason-code-catalog.mjs";

const repositoryRoot = join(import.meta.dirname, "..");
const catalogPath = join(repositoryRoot, "docs/company-os/REASON_CODE_CATALOG.v1.json");
const catalog = JSON.parse(readFileSync(catalogPath, "utf8"));
const clone = (value) => JSON.parse(JSON.stringify(value));

test("the repository's named emitters are fully cataloged", () => {
  const report = audit({ catalog, repositoryRoot });
  assert.equal(report.ok, true, report.errors.join("\n"));
  assert.equal(report.catalog.codeCount, 45);
  assert.equal(report.observed.uniqueCodeCount, 45);
  assert.ok(report.observed.occurrenceCount >= report.observed.uniqueCodeCount);
  assert.deepEqual(
    report.occurrences
      .filter(({ code }) => code === "extension_application_refused")
      .map(({ source }) => source)
      .sort(),
    ["src/company_os/application_kernel.rs", "src/company_os/extension_transport.rs"],
  );
});

test("an unknown value at a named emitter fails closed", () => {
  const sourcePath = "src/company_os/adaptive_retrieval.rs";
  const source = readFileSync(join(repositoryRoot, sourcePath), "utf8");
  const report = audit({
    catalog,
    repositoryRoot,
    sourceOverrides: {
      [sourcePath]: source.replace("baseline_for_every_route", "unknown_route_code"),
    },
  });
  assert.equal(report.ok, false);
  assert.ok(report.errors.some((error) => error.includes("unknown code unknown_route_code")));
});

test("removing a runtime value from the catalog fails in the runtime direction", () => {
  const drifted = clone(catalog);
  drifted.codes = drifted.codes.filter((entry) => entry.code !== "baseline_for_every_route");
  const report = audit({ catalog: drifted, repositoryRoot });
  assert.equal(report.ok, false);
  assert.ok(report.errors.some((error) => error.includes("unknown code baseline_for_every_route")));
});

test("adding an unobserved catalog value fails in the catalog direction", () => {
  const drifted = clone(catalog);
  drifted.codes.push({
    code: "catalog_only_probe",
    match: "exact",
    meaning: "Test-only catalog entry.",
    emitter: "run_settlement_code",
    owner: "test",
    remediation: "Remove the probe.",
    retryable: false,
  });
  const report = audit({ catalog: drifted, repositoryRoot });
  assert.equal(report.ok, false);
  assert.ok(report.errors.includes("catalog code is not emitted: catalog_only_probe"));
});

test("metric cardinality rejects tenant and correlation labels", () => {
  const drifted = clone(catalog);
  drifted.metric_contract.series[0].labels.push("company_id");
  const errors = validateCatalog(drifted);
  assert.ok(errors.some((error) => error.includes("forbidden label company_id")));
});

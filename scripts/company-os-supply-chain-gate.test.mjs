import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

import { EXCEPTIONS_PATH, cargoFindings, evaluate, npmFindings } from "./company-os-supply-chain-gate.mjs";

const root = resolve(new URL("..", import.meta.url).pathname);
const ledger = JSON.parse(readFileSync(resolve(root, EXCEPTIONS_PATH), "utf8"));

const cargoReport = { vulnerabilities: { count: 1, list: [{ advisory: { id: "RUSTSEC-0000-0001", title: "t" }, package: { name: "demo", version: "1.0.0" }, versions: { patched: [">=1.0.1"] } }] } };
const npmReport = { vulnerabilities: { next: { severity: "critical", range: "<1", fixAvailable: true, via: [{ url: "https://github.com/advisories/GHSA-xxxx", title: "bypass", severity: "critical" }] } } };
const findings = [...cargoFindings(cargoReport), ...npmFindings(npmReport)];

test("findings without an exception, or with an expired one, fail the gate", () => {
  const none = evaluate({ findings, exceptions: [], now: "2026-09-15T00:00:00Z" });
  assert.equal(none.verdict, "fail");
  assert.equal(none.unexcepted.length, 2);

  const exceptions = [
    { ecosystem: "cargo", id: "RUSTSEC-0000-0001", package: "demo", owner: "o", justification: "j", expires_at: "2026-10-01" },
    { ecosystem: "npm", id: "GHSA-xxxx", package: "next", owner: "o", justification: "j", expires_at: "2026-10-01" },
  ];
  const live = evaluate({ findings, exceptions, now: "2026-09-15T00:00:00Z" });
  assert.equal(live.verdict, "pass");
  assert.equal(live.covered.length, 2);

  const expired = evaluate({ findings, exceptions, now: "2026-10-01T00:00:00Z" });
  assert.equal(expired.verdict, "fail");
  assert.equal(expired.expired.length, 2, "an exception expires on its date, not after it");

  const unowned = evaluate({ findings, exceptions: exceptions.map((e) => ({ ...e, owner: "" })), now: "2026-09-15T00:00:00Z" });
  assert.equal(unowned.verdict, "fail", "an exception without an owner is not an exception");
});

test("the committed exception ledger is owned, justified, and expires within 31 days of opening", () => {
  assert.equal(ledger.schema, "hsm.company_os.vulnerability_exceptions.v1");
  const keys = new Set();
  for (const e of ledger.exceptions) {
    const key = `${e.ecosystem}:${e.id}:${e.package}`;
    assert.ok(!keys.has(key), `duplicate exception ${key}`); keys.add(key);
    assert.match(e.owner, /@/, `${key}: owner must be a reachable person`);
    assert.ok(e.justification.length > 20, `${key}: justification required`);
    const opened = Date.parse(`${e.opened_at}T00:00:00Z`);
    const expires = Date.parse(`${e.expires_at}T00:00:00Z`);
    assert.ok(expires - opened <= 31 * 86400000 && expires > opened, `${key}: exceptions expire within 31 days`);
  }
});

test("the newest committed gate evidence passed at its generation time", () => {
  const dir = resolve(root, "docs/company-os/evidence/supply-chain");
  const files = readdirSync(dir).filter((n) => n.endsWith("-supply-chain-gate.json")).sort();
  assert.ok(files.length > 0);
  const evidence = JSON.parse(readFileSync(resolve(dir, files.at(-1)), "utf8"));
  assert.equal(evidence.schema, "hsm.company_os.supply_chain_gate.v1");
  assert.equal(evidence.release_authority, "none");
  assert.equal(evidence.summary.verdict, "pass");
  assert.ok(evidence.summary.findings > 0, "the gate must have seen the real findings, not an empty report");
});

test("the supply-chain gate runs in a dedicated, SHA-pinned workflow", () => {
  const workflow = readFileSync(resolve(root, ".github/workflows/company-os-supply-chain.yml"), "utf8");
  assert.match(workflow, /cargo audit --json/);
  assert.match(workflow, /npm .*audit --omit=dev --json/);
  assert.match(workflow, /company-os-supply-chain-gate\.mjs/);
  for (const ref of [...workflow.matchAll(/uses:\s*([^\s#]+)/g)].map((m) => m[1])) assert.match(ref, /@[0-9a-f]{40}$/, `unpinned action ${ref}`);
});

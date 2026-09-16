import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { validateManifest, DISCLAIMER } from "../scripts/validate-manifest.mjs";

const fixtures = new URL("./fixtures/", import.meta.url).pathname;
const load = (name) => JSON.parse(readFileSync(join(fixtures, name), "utf8"));
const report = (manifest) => readFileSync(join(fixtures, manifest.report.path), "utf8");
const NOW = () => Date.parse("2026-02-01T00:00:00Z");

test("a consistent broad manifest passes and carries the disclaimer", () => {
  const manifest = load("valid.json");
  const result = validateManifest(manifest, { reportText: report(manifest), now: NOW });
  assert.deepEqual(result.errors, []);
  assert.equal(result.ok, true);
  assert.match(result.disclaimer, /not RPC honesty/);
  assert.equal(result.disclaimer, DISCLAIMER);
});

const expected = {
  "reject-same-symbol-other-chain.json": "chain-mismatch",
  "reject-wrong-target-report.json": "report-target-mismatch",
  "reject-fake-pin.json": "pin-header-mismatch",
  "reject-placeholder-pin.json": "pin-placeholder",
  "reject-unknown-as-pass.json": "unknown-as-pass",
  "reject-pass-without-evidence.json": "pass-without-evidence",
  "reject-malformed-address.json": "address-malformed",
  "reject-conflicting-identity.json": "conflicting-identity",
  "reject-unpinned-scope-chain.json": "scope-chain-unpinned",
  "reject-unresolved-with-value.json": "metadata-unresolved-value",
  "reject-fork-unverified.json": "fork-unverified",
  "reject-unbounded-language.json": "unbounded-language",
};

for (const [file, code] of Object.entries(expected)) {
  test(`${file} is rejected with ${code}`, () => {
    const manifest = load(file);
    const result = validateManifest(manifest, { reportText: report(manifest), now: NOW });
    assert.equal(result.ok, false, `${file} must not pass`);
    assert.ok(result.errors.some((e) => e.code === code), `expected ${code}, got ${result.errors.map((e) => e.code).join(",")}`);
  });
}

test("every reject fixture on disk is covered by an expectation", () => {
  const onDisk = readdirSync(fixtures).filter((f) => f.startsWith("reject-") && f.endsWith(".json"));
  assert.deepEqual(onDisk.sort(), Object.keys(expected).sort());
});

test("a packet needs no ratings or report, but still needs identity, pin and declarations", () => {
  const manifest = load("valid.json");
  const packet = { ...manifest, mode: "packet", ratings: undefined, report: null, checks: [], findings: [], summary: { passed: [] } };
  assert.equal(validateManifest(packet, { now: NOW }).ok, true);
  const noPin = { ...packet, pins: [] };
  assert.ok(validateManifest(noPin, { now: NOW }).errors.some((e) => e.code === "pin-missing"));
  const assumedChain = { ...packet, observed: { ...packet.observed, chain_id_source: "assumed" } };
  assert.ok(validateManifest(assumedChain, { now: NOW }).errors.some((e) => e.code === "chain-source"));
});

test("a broad report cannot omit a surface or use a bare 'safe' overall", () => {
  const manifest = load("valid.json");
  const missing = { ...manifest, ratings: { ...manifest.ratings, external_dependencies: undefined } };
  assert.ok(validateManifest(missing, { reportText: report(manifest), now: NOW }).errors.some((e) => e.code === "rating-missing"));
  const bare = { ...manifest, summary: { ...manifest.summary, overall: "SAFE" } };
  assert.ok(validateManifest(bare, { reportText: report(manifest), now: NOW }).errors.some((e) => e.code === "unbounded-verdict"));
});

test("target and finding identities must be present and consistent in scope", () => {
  const manifest = load("valid.json");
  const withoutTarget = { ...manifest, scope: manifest.scope.filter((entry) => entry.role !== "target") };
  assert.ok(validateManifest(withoutTarget, { reportText: report(manifest), now: NOW }).errors.some((e) => e.code === "scope-target"));

  const wrongRuntime = structuredClone(manifest);
  wrongRuntime.scope[0].code_hash = "0x" + "ff".repeat(32);
  assert.ok(validateManifest(wrongRuntime, { reportText: report(manifest), now: NOW }).errors.some((e) => e.code === "conflicting-identity"));

  const outsideScope = structuredClone(manifest);
  outsideScope.findings[0].address = "0x4000000000000000000000000000000000000004";
  assert.ok(validateManifest(outsideScope, { reportText: report(manifest), now: NOW }).errors.some((e) => e.code === "finding-scope"));
});

test("focused and broad validation requires the report and its exact target declaration", () => {
  const manifest = load("valid.json");
  assert.ok(validateManifest(manifest, { now: NOW }).errors.some((e) => e.code === "report-unread"));
  const noTarget = { ...manifest, report: { path: manifest.report.path } };
  assert.ok(validateManifest(noTarget, { reportText: report(manifest), now: NOW }).errors.some((e) => e.code === "report-target-mismatch"));
});

test("a future-dated pin is rejected", () => {
  const manifest = load("valid.json");
  const result = validateManifest(manifest, { reportText: report(manifest), now: () => Date.parse("2025-12-01T00:00:00Z") });
  assert.ok(result.errors.some((e) => e.code === "pin-future"));
});

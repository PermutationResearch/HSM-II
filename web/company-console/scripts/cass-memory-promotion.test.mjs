// Contract test for the cm (cass_memory_system) -backed memory-promotion
// evidence mapper. The pure mapper is exercised with fixture cm JSON so the
// test is deterministic without the cm binary; a second block exercises the
// live collector and skips cleanly when cm is absent.
// Run with: node --disable-warning=ExperimentalWarning --experimental-strip-types --test <this file>
import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  CASS_MEMORY_PROMOTION_SCHEMA,
  collectCassMemoryPromotionEvidence,
  mapCassMemoryPromotionEvidence,
} from "../../../scripts/company-os-cass-memory-promotion.mjs";

const okCommand = (command, json) => ({ command, ok: true, status: 0, json });

test("mapper reports unavailable when cm is not installed", () => {
  const evidence = mapCassMemoryPromotionEvidence({
    cmInstalled: false,
    commands: [],
    candidateRule: "Prefer dry-run before customer writes",
  });
  assert.equal(evidence.schema, CASS_MEMORY_PROMOTION_SCHEMA);
  assert.equal(evidence.available, false);
  assert.equal(evidence.cm_installed, false);
  assert.match(evidence.unavailable_reason, /cm executable/);
  assert.deepEqual(evidence.promoted_rules, []);
});

test("mapper reports available with an empty playbook without inventing rules", () => {
  const commands = [
    okCommand("cm context 'task' --json", {
      data: { relevantBullets: [], antiPatterns: [], deprecatedWarnings: [] },
    }),
    okCommand("cm top --json", { data: { bullets: [] } }),
    okCommand("cm stats --json", { data: { total: 0, atRiskCount: 0, staleCount: 0 } }),
    okCommand("cm stale --json", { data: { threshold: 90, count: 0 } }),
    okCommand("cm similar 'rule' --json", { data: { results: [] } }),
  ];
  const evidence = mapCassMemoryPromotionEvidence({
    cmInstalled: true,
    commands,
    candidateRule: "Prefer dry-run before customer writes",
  });
  assert.equal(evidence.available, true);
  assert.equal(evidence.playbook_total, 0);
  assert.deepEqual(evidence.promoted_rules, []);
  assert.equal(evidence.candidate_backing.already_present, false);
  assert.equal(evidence.unavailable_reason, null);
  // The real command contract must be recorded, not invented.
  assert.ok(evidence.command_contract.every((entry) => entry.command.startsWith("cm ")));
});

test("mapper maps real cm playbook bullets into promotion candidates with clamped confidence", () => {
  const commands = [
    okCommand("cm context 'task' --json", {
      data: {
        relevantBullets: [{ id: "b2", text: "Scope memory per company" }],
        antiPatterns: [{ id: "ap1", text: "Never write before verify" }],
        deprecatedWarnings: [{ id: "dep1", text: "Old rule retired" }],
      },
    }),
    okCommand("cm top --json", {
      data: {
        bullets: [
          { id: "b1", text: "Prefer dry-run before customer writes", score: 1.4, scope: "company", category: "safety" },
          { id: "b2", text: "Scope memory per company", score: 0.82 },
        ],
      },
    }),
    okCommand("cm stats --json", { data: { total: 2, atRiskCount: 0, staleCount: 1 } }),
    okCommand("cm stale --json", { data: { threshold: 60, count: 1 } }),
    okCommand("cm similar 'rule' --json", {
      data: { results: [{ id: "b1", text: "Prefer dry-run before customer writes", score: 0.95 }] },
    }),
  ];
  const evidence = mapCassMemoryPromotionEvidence({
    cmInstalled: true,
    commands,
    candidateRule: "Prefer dry-run before customer writes",
  });
  assert.equal(evidence.available, true);
  assert.equal(evidence.playbook_total, 2);
  assert.equal(evidence.promoted_rules.length, 2);
  // Confidence is clamped to [0,1].
  assert.equal(evidence.promoted_rules[0].confidence, 1);
  assert.equal(evidence.promoted_rules[0].id, "b1");
  assert.equal(evidence.promoted_rules[1].confidence, 0.82);
  assert.equal(evidence.anti_patterns.length, 2); // antiPatterns + deprecatedWarnings
  assert.equal(evidence.candidate_backing.already_present, true);
  assert.equal(evidence.confidenceDecay.thresholdDays, 60);
  assert.equal(evidence.confidenceDecay.staleCount, 1);
});

test("mapper is unavailable when a required deterministic command failed", () => {
  const commands = [
    okCommand("cm context 'task' --json", { data: { relevantBullets: [] } }),
    { command: "cm top --json", ok: false, status: 1, json: null },
    okCommand("cm stats --json", { data: { total: 0 } }),
    okCommand("cm stale --json", { data: { threshold: 90 } }),
    okCommand("cm similar 'rule' --json", { data: { results: [] } }),
  ];
  const evidence = mapCassMemoryPromotionEvidence({
    cmInstalled: true,
    commands,
    candidateRule: "x",
  });
  assert.equal(evidence.available, false);
  assert.match(evidence.unavailable_reason, /cm top/);
});

const cmProbe = spawnSync("cm", ["--version"], { encoding: "utf8" });
const cmAvailable = cmProbe.status === 0;

test(
  "live cm collector returns a real command contract",
  { skip: cmAvailable ? false : "cm binary not available; live cass_memory_system path not exercised" },
  () => {
    const evidence = collectCassMemoryPromotionEvidence({
      query: "Company OS persona sidecar readiness",
      candidateRule: "Prefer dry-run before customer writes",
    });
    assert.equal(evidence.schema, CASS_MEMORY_PROMOTION_SCHEMA);
    assert.equal(evidence.cm_installed, true);
    assert.ok(evidence.command_contract.length >= 4);
    assert.ok(evidence.command_contract.every((entry) => entry.command.startsWith("cm ")));
    // playbook_total is a real integer read from cm stats.
    assert.equal(typeof evidence.playbook_total, "number");
  },
);

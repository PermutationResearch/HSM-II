import assert from "node:assert/strict";
import test from "node:test";

import {
  COMPANY_OS_QUALITY_PACK,
  previewCompanyOsQualityPromotion,
  readCompanyOsQualityPack,
  selectCompanyOsQualityContext,
} from "./quality-pack.js";

test("quality pack preserves every reviewed corpus proposal exactly once", () => {
  assert.deepEqual(
    Object.fromEntries(
      Object.entries(COMPANY_OS_QUALITY_PACK.sections).map(([section, records]) => [
        section,
        records.length,
      ]),
    ),
    { memory: 25, skills: 25, evals: 6, documentation: 25 },
  );

  const records = Object.values(COMPANY_OS_QUALITY_PACK.sections).flat();
  assert.equal(records.length, 81);
  assert.equal(new Set(records.map((record) => record.id)).size, 81);
  assert.ok(records.every((record) => record.lifecycle === "packaged_candidate"));
  assert.ok(records.every((record) => record.requiresHumanReview));
  assert.ok(records.every((record) => record.autoPromote === false));
});

test("quality pack is harness-neutral and explicitly read-only", () => {
  assert.equal(COMPANY_OS_QUALITY_PACK.readOnly, true);
  for (const harness of ["codex", "claude-code", "pi", "omp", "future-company-os-harness"] as const) {
    assert.ok(COMPANY_OS_QUALITY_PACK.harnesses.includes(harness));
  }
  assert.match(COMPANY_OS_QUALITY_PACK.contract.evidencePolicy, /not proof/);
  assert.match(COMPANY_OS_QUALITY_PACK.contract.promotionPolicy, /No record writes live memory/);
});

test("quality pack reader filters by section, query, and bounded limit", () => {
  const memories = readCompanyOsQualityPack({ section: "memory" });
  assert.deepEqual(memories.counts.bySection, {
    memory: 25,
    skills: 25,
    evals: 6,
    documentation: 25,
  });
  assert.equal(memories.counts.available, 25);
  assert.equal(memories.records.length, 25);
  assert.ok(memories.records.every((entry) => entry.section === "memory"));

  const browser = readCompanyOsQualityPack({ section: "skills", query: "browser-verification-loop", limit: 3 });
  assert.equal(browser.counts.returned, 3);
  assert.ok(browser.counts.matched > browser.counts.returned);
  assert.ok(browser.records.every((entry) => entry.record.consolidationGroup === "browser-verification-loop"));

  const noMatch = readCompanyOsQualityPack({ query: "definitely-not-a-quality-pack-token" });
  assert.equal(noMatch.counts.matched, 0);
  assert.deepEqual(noMatch.records, []);
});

test("eval candidates retain the six mined failure classes", () => {
  assert.deepEqual(
    COMPANY_OS_QUALITY_PACK.sections.evals.map((record) => record.failureClass),
    [
      "incorrect assumption",
      "network or service",
      "missing dependency or file",
      "permission or authority",
      "build or test failure",
      "resource exhaustion",
    ],
  );
});

test("task-aware selection is positive-match only, bounded, and consolidated", () => {
  const browser = selectCompanyOsQualityContext({
    task: "Inspect the frontend in the browser, navigate to the page, and verify it with a screenshot.",
    harness: "codex",
    limit: 4,
    maxChars: 1400,
  });
  assert.equal(browser.schema, "hsm.company_os_quality_context.v1");
  assert.equal(browser.readOnly, true);
  assert.equal(browser.harness, "codex");
  assert.ok(browser.selected > 0 && browser.selected <= 4);
  assert.equal(
    new Set(browser.records.map((record) => record.consolidationGroup)).size,
    browser.records.length,
  );
  assert.ok(browser.records.some((record) => record.consolidationGroup.includes("browser")));
  assert.ok(browser.rendered.length <= 1400);
  assert.match(browser.rendered, /instruction_authority=none/);

  const none = selectCompanyOsQualityContext({ task: "xyqv zzqj" });
  assert.equal(none.selected, 0);
  assert.equal(none.rendered, "");
});

test("promotion preview consolidates candidates and performs no writes", () => {
  const preview = previewCompanyOsQualityPromotion({
    candidateIds: [
      "proposal_d31049f76591383886b869f7",
      "proposal_c1dd6886c048b499d17384e1",
      "proposal_63416125804cb8ee8799b395",
      "proposal_does_not_exist",
    ],
  });
  assert.equal(preview.readOnly, true);
  assert.equal(preview.writesPerformed, false);
  assert.equal(preview.reviewRequired, true);
  assert.deepEqual(preview.unknownCandidateIds, ["proposal_does_not_exist"]);
  assert.equal(preview.artifacts.length, 2);
  const browserSkill = preview.artifacts.find(
    (artifact) => artifact.consolidationGroup === "browser-verification-loop",
  );
  assert.equal(browserSkill?.kind, "skill");
  assert.equal(browserSkill?.sourceCandidateIds.length, 2);
  assert.match(browserSkill?.destination ?? "", /SKILL\.md$/);
  assert.ok(preview.gates.includes("focused_eval_or_smoke"));
});

test("consolidated read collapses near-duplicate candidates per group", () => {
  const all = readCompanyOsQualityPack({ section: "memory" });
  const consolidated = readCompanyOsQualityPack({ section: "memory", consolidated: true });

  assert.ok(consolidated.records.length < all.records.length);
  const groups = consolidated.records.map((entry) => entry.record.consolidationGroup);
  assert.equal(new Set(groups).size, groups.length);

  const governed = consolidated.records.find(
    (entry) => entry.record.consolidationGroup === "governed-effects-and-settlement",
  );
  assert.ok(governed);
  assert.ok(governed.record.provenance.evidenceDigests.length > 1);

  // The default read stays unconsolidated and keeps the full mined set.
  assert.equal(all.records.length, 25);
});

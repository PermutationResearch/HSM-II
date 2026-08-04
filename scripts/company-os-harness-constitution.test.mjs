import assert from "node:assert/strict";
import test from "node:test";

import {
  evaluateInstructionBudget,
  isReadingOrderRedirect,
} from "./company-os-harness-constitution.mjs";
import { validateReleaseAdmission } from "./company-os-release-admission.mjs";

test("instruction ceilings allow replacement but reject prompt growth", () => {
  const baseline = { total_lines: 20, files: { "AGENTS.md": 10, "x/SKILL.md": 10 } };
  assert.deepEqual(
    evaluateInstructionBudget(baseline, { "AGENTS.md": 10, "x/SKILL.md": 10 }).errors,
    [],
  );
  assert.match(
    evaluateInstructionBudget(baseline, { "AGENTS.md": 11, "x/SKILL.md": 9 }).errors[0],
    /AGENTS\.md.*exceeds frozen ceiling/,
  );
  assert.deepEqual(
    evaluateInstructionBudget(baseline, { "AGENTS.md": 9, "x/SKILL.md": 9, "new/SKILL.md": 2 }).errors,
    [],
  );
  assert.match(
    evaluateInstructionBudget(baseline, { "AGENTS.md": 10, "x/SKILL.md": 10, "new/SKILL.md": 1 }).errors[0],
    /instruction total 21/,
  );
});

test("reading-order redirect detection rejects redirect files without flagging OCR tables", () => {
  assert.equal(isReadingOrderRedirect("Agents should read `AGENTS.md` first.\n"), true);
  assert.equal(isReadingOrderRedirect("| Reading order detection | no | yes |\n"), false);
});

const goodNotice = `
release: v2.0.0
quarter: 2026-Q3
announced-at: 2026-07-01T09:00:00-04:00
release-at: 2026-08-01T09:00:00-04:00
named-human: Ada Operator
telephone: +1 416 555 0100
business-hours: 09:00-17:00 weekdays
timezone: America/Toronto
`;

test("release admission proves quarterly cadence, notice, and human accountability", () => {
  const admitted = validateReleaseAdmission({
    text: goodNotice,
    expectedRelease: "v2.0.0",
    now: "2026-08-01T10:00:00-04:00",
    noticeCommittedAt: "2026-07-01T09:05:00-04:00",
    releaseHistory: [{ release: "v1.0.0", releasedAt: "2026-05-01T12:00:00Z" }],
  });
  assert.equal(admitted.ok, true, admitted.errors.join("\n"));

  const missingBusinessHours = validateReleaseAdmission({
    text: goodNotice.replace("business-hours: 09:00-17:00 weekdays\n", ""),
    expectedRelease: "v2.0.0",
    now: "2026-08-01T10:00:00-04:00",
    noticeCommittedAt: "2026-07-01T09:05:00-04:00",
  });
  assert.equal(missingBusinessHours.ok, false);
  assert.match(missingBusinessHours.errors.join("\n"), /missing release notice field: business-hours/);

  const tooLate = validateReleaseAdmission({
    text: goodNotice.replace("2026-07-01T09:00:00-04:00", "2026-07-25T09:00:00-04:00"),
    expectedRelease: "v2.0.0",
    now: "2026-08-01T10:00:00-04:00",
    noticeCommittedAt: "2026-07-25T09:05:00-04:00",
  });
  assert.equal(tooLate.ok, false);
  assert.match(tooLate.errors.join("\n"), /less than 14 days|not committed at least 14 days/);

  const secondQuarterlyRelease = validateReleaseAdmission({
    text: goodNotice,
    expectedRelease: "v2.0.0",
    now: "2026-08-01T10:00:00-04:00",
    noticeCommittedAt: "2026-07-01T09:05:00-04:00",
    releaseHistory: [{ release: "v1.9.0", releasedAt: "2026-07-15T12:00:00Z" }],
  });
  assert.equal(secondQuarterlyRelease.ok, false);
  assert.match(secondQuarterlyRelease.errors.join("\n"), /already contains release v1\.9\.0/);
});

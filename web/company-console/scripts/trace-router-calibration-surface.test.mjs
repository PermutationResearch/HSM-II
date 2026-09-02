import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const page = readFileSync(
  new URL("../app/workspace/quality/decision-calibration/page.tsx", import.meta.url),
  "utf8",
);
const client = readFileSync(
  new URL("../app/lib/trace-router-calibration.ts", import.meta.url),
  "utf8",
);
const cards = readFileSync(
  new URL("../app/components/console/RunStoryDecisionCards.tsx", import.meta.url),
  "utf8",
);
const shell = readFileSync(
  new URL("../app/components/console/ConsoleAppShell.tsx", import.meta.url),
  "utf8",
);

test("calibration surface states the target honestly and exposes scientific gates", () => {
  assert.match(page, /Route-label calibration/);
  assert.match(page, /not\s+a probability of business success/i);
  assert.match(page, /training cutoff/i);
  assert.match(page, /Brier score/);
  assert.match(page, /Calibration error/);
  assert.match(page, /Fallback reasons/);
  assert.match(page, /Censoring reasons/);
  assert.match(page, /Cost evidence/);
  assert.match(page, /Latency evidence/);
  assert.match(page, /Compare immutable policy evidence/);
});

test("expected loss remains visibly shadow-only and authority-free", () => {
  assert.match(page, /Expected loss · shadow only/);
  assert.match(page, /authority: none/);
  assert.match(page, /acceptable outcome/i);
  assert.match(page, /routing=false · admission=false · promotion=false · gates=false/);
  assert.match(client, /changesRouting: false/);
  assert.match(client, /changesAdmission: false/);
  assert.match(client, /changesPromotion: false/);
  assert.match(client, /changesGates: false/);
});

test("decision cards and Proof navigation link to calibration", () => {
  assert.match(cards, /route-label probability, not success probability/i);
  assert.match(cards, /\/workspace\/quality\/decision-calibration/);
  assert.match(shell, /href: "\/workspace\/quality\/decision-calibration", label: "Calibration"/);
});

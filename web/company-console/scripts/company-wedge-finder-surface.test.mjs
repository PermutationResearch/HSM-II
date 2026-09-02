import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

const ROOT = resolve(import.meta.dirname, "..");
const component = readFileSync(resolve(ROOT, "app/components/workspace/FirstRunOnboarding.tsx"), "utf8");

test("first-run surface asks for the three inputs that produce one wedge", () => {
  assert.match(component, /data-testid="company-wedge-finder"/);
  assert.match(component, /data-testid="company-wedge-company-type"/);
  assert.match(component, /data-testid="company-wedge-workflow"/);
  assert.match(component, /data-testid="company-wedge-outcome"/);
  assert.match(component, /recommendCompanyWedge/);
  assert.match(component, /Recommended wedge/);
  assert.match(component, /Before/);
  assert.match(component, /After/);
  assert.match(component, /One-week proof/);
});

test("the generated wedge stays on the existing explicit AgentChat task path", () => {
  assert.match(component, /data-testid="company-wedge-use"/);
  assert.match(component, /data-testid="company-wedge-run"/);
  assert.match(component, /onRun=\{\(\) => void runProofDemo\(undefined, wedgeRecommendation\.prompt\)\}/);
  assert.match(component, /fetch\("\/api\/agent-chat-reply\/stream"/);
  assert.match(component, /method: "POST"/);
  assert.match(component, /forceWorkerDispatch: true/);
  assert.match(component, /Nothing runs until you choose Use this workflow or Run first step/);
});

test("the first-use recommendation does not create work while the operator is answering", () => {
  const finderStart = component.indexOf('data-testid="company-wedge-finder"');
  const finderEnd = component.indexOf("export function FirstRunOnboarding", finderStart);
  const finder = component.slice(finderStart, finderEnd);

  assert.ok(finderStart >= 0, "wedge finder must exist");
  assert.ok(finderEnd > finderStart, "wedge finder boundary must exist");
  assert.doesNotMatch(finder, /fetch\(/);
  assert.match(finder, /Nothing runs until you choose/);
});

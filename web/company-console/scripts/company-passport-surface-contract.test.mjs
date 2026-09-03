import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const component = fs.readFileSync(path.join(root, "app/components/workspace/CompanyPassportOnboarding.tsx"), "utf8");
const route = fs.readFileSync(path.join(root, "app/workspace/companies/new/page.tsx"), "utf8");

test("new company route exposes the durable Company Passport surface", () => {
  assert.match(route, /CompanyPassportOnboarding/);
  assert.match(component, /data-testid="company-passport-onboarding"/);
  assert.match(component, /Company Passport checkpoints/);
});

test("onboarding starts from evidence and business decisions rather than technical configuration", () => {
  assert.match(component, /Show us how the company already works/);
  assert.match(component, /Review what we learned/);
  assert.match(component, /Decide where Company OS must stop/);
  assert.doesNotMatch(component, /database URL|bearer token|migration version|decision_mode slug/i);
});

test("onboarding asks for the company invoice format and keeps custom references reviewable", () => {
  assert.match(component, /Use the adapted baseline/);
  assert.match(component, /Share an existing invoice/);
  assert.match(component, /Describe a preferred format/);
  assert.match(component, /existing Passport evidence chain/);
  assert.match(component, /will not silently replace the approved company format/);
  assert.match(component, /document-branding-request/);
});

test("activation uses separate change-set and authority confirmations", () => {
  assert.match(component, /I reviewed the proposed workflows and controls/);
  assert.match(component, /I am authorized to create this company workspace/);
  assert.match(component, /Authorize and create workspace/);
  assert.doesNotMatch(component, /Approve all/);
});

test("accessibility and recovery contracts are visible in the source", () => {
  assert.match(component, /aria-live="polite"/);
  assert.match(component, /role="alert"/);
  assert.match(component, /Choose files/);
  assert.match(component, /Activation stopped safely/);
  assert.match(component, /could not verify setup authority/);
  assert.match(component, /commissioning-receipt/);
});

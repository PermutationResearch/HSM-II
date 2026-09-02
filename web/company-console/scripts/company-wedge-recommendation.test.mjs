import assert from "node:assert/strict";
import test from "node:test";

import {
  recommendCompanyWedge,
} from "../app/lib/company-wedge-recommendation.ts";

test("recommends a cash-collection wedge from an invoice workflow", () => {
  const result = recommendCompanyWedge({
    companyType: "Professional services",
    recurringWorkflow: "chasing overdue invoices",
    desiredOutcome: "collect payments within 7 days",
  });

  assert.equal(result.id, "cash-collection");
  assert.equal(result.title, "Invoice follow-up");
  assert.match(result.rationale, /collect payments within 7 days/);
  assert.match(result.before, /chasing overdue invoices/);
  assert.match(result.after, /owned sequence/);
  assert.ok(result.capabilities.length >= 3);
  assert.match(result.prompt, /Company type: Professional services/);
  assert.match(result.prompt, /Desired outcome: collect payments within 7 days/);
  assert.match(result.prompt, /Do not claim completion without evidence/);
});

test("workflow language outranks a broad company-type match", () => {
  const result = recommendCompanyWedge({
    companyType: "SaaS / software",
    recurringWorkflow: "triage support tickets and route escalations",
    desiredOutcome: "first response in under two hours",
  });

  assert.equal(result.id, "support-triage");
  assert.match(result.title, /Support/);
  assert.match(result.successMetric, /first-response time/);
});

test("service operations becomes the concrete wedge for field scheduling work", () => {
  const result = recommendCompanyWedge({
    companyType: "Field services",
    recurringWorkflow: "schedule technicians for maintenance jobs",
    desiredOutcome: "assign every job within one business hour",
  });

  assert.equal(result.id, "service-operations");
  assert.match(result.prompt, /request-to-dispatch/);
  assert.match(result.after, /approvals/);
});

test("unknown or incomplete input still returns one bounded generic wedge", () => {
  const result = recommendCompanyWedge({
    companyType: "  Other  ",
    recurringWorkflow: "   ",
    desiredOutcome: "   ",
  });

  assert.equal(result.id, "generic-request-to-completion");
  assert.match(result.rationale, /a recurring workflow/);
  assert.match(result.prompt, /reduce turnaround time and make ownership visible/);
  assert.equal(result.prompt.includes("undefined"), false);
});

import assert from "node:assert/strict";
import test from "node:test";

import {
  EMPTY_PASSPORT_SESSION,
  SAFE_DEFAULT_DECISIONS,
  buildOnboardingTranscript,
  canAdvanceFrom,
  documentBrandingMissing,
  industryPackId,
  identityMissing,
  normalizePassportDraft,
  stageState,
} from "../app/lib/company-passport.ts";

const identity = {
  companyName: "Gestion Velora Inc.",
  industry: "Property management",
  primaryLocation: "Montréal, Québec",
  preferredLocale: "fr-CA",
  ownerName: "Authorized Owner",
  ownerEmail: "owner@gestionvelora.com",
};

const draft = {
  company_name: "Gestion Velora Inc.",
  industry: "property_management",
  vertical_template: "property_management",
  pack_contract_id: "property_management_ops_v1",
  workflows: [
    { title: "Resident triage", owner_role: "property_admin", priority: "high", sla_target: "same_day", approval: "auto" },
  ],
  policy_rules: [
    { action_type: "send_message", risk_level: "low", decision_mode: "auto", approver_role: "property_admin" },
    { action_type: "refund", risk_level: "high", decision_mode: "admin_required", amount_min: 0, approver_role: "owner" },
    { action_type: "refund", risk_level: "high", decision_mode: "auto", amount_min: 0, approver_role: "finance_admin" },
    { action_type: "legal_reply", risk_level: "critical", decision_mode: "admin_required", approver_role: "owner" },
    { action_type: "update_budget", risk_level: "critical", decision_mode: "auto", approver_role: "owner" },
  ],
  kpi_gates: [],
  risk_gates: [],
  missing_critical_items: [],
  confidence_by_field: {},
};

test("safe normalization removes automatic material actions and duplicate policies", () => {
  const normalized = normalizePassportDraft(draft, SAFE_DEFAULT_DECISIONS);
  assert.equal(normalized.workflows[0].approval, "admin_required");
  assert.equal(normalized.policy_rules.filter((rule) => rule.action_type === "refund").length, 1);
  assert.equal(normalized.policy_rules.find((rule) => rule.action_type === "send_message")?.decision_mode, "admin_required");
  assert.equal(normalized.policy_rules.find((rule) => rule.action_type === "legal_reply")?.decision_mode, "blocked");
  assert.equal(normalized.policy_rules.find((rule) => rule.action_type === "update_budget")?.decision_mode, "blocked");
});

test("blocked external messaging is stricter than draft-only", () => {
  const normalized = normalizePassportDraft(draft, { ...SAFE_DEFAULT_DECISIONS, externalMessages: "blocked" });
  assert.equal(normalized.policy_rules.find((rule) => rule.action_type === "send_message")?.decision_mode, "blocked");
});

test("identity readiness requires business facts and an authorized email", () => {
  assert.deepEqual(identityMissing(identity), []);
  assert.ok(identityMissing({ ...identity, ownerEmail: "not-an-email" }).includes("valid owner email"));
});

test("Gestion Velora selects its dedicated Company OS roster while other property companies keep the generic pack", () => {
  assert.equal(industryPackId("Property management", "Gestion Velora Inc."), "gestion_velora");
  assert.equal(industryPackId("Property management", "Other Property Manager"), "property_management");
});

test("invoice setup makes the baseline explicit and gates unresolved custom requests", () => {
  assert.deepEqual(documentBrandingMissing(EMPTY_PASSPORT_SESSION.documentBranding), []);
  assert.deepEqual(documentBrandingMissing({
    ...EMPTY_PASSPORT_SESSION.documentBranding,
    mode: "reference_invoice",
    status: "pending_review",
  }), ["existing invoice or template"]);
  assert.deepEqual(documentBrandingMissing({
    ...EMPTY_PASSPORT_SESSION.documentBranding,
    mode: "describe_preferred_format",
    status: "pending_review",
  }), ["preferred invoice format description"]);
  assert.deepEqual(documentBrandingMissing({
    ...EMPTY_PASSPORT_SESSION.documentBranding,
    mode: "reference_invoice",
    status: "pending_review",
    reference_evidence_names: ["invoice-template.pdf"],
  }), []);
});

test("activation stays blocked until evidence gates and both confirmations are complete", () => {
  const base = {
    ...EMPTY_PASSPORT_SESSION,
    identity,
    operatingNotes: "Human approval is required for external messages and payments.",
    draft: normalizePassportDraft(draft),
  };
  assert.equal(stageState(base, "identity"), "verified");
  assert.equal(stageState(base, "verify"), "needs_decision");
  assert.equal(canAdvanceFrom(base, "verify"), false);
  const authorized = { ...base, authorityConfirmed: true, changeSetConfirmed: true };
  assert.equal(stageState(authorized, "verify"), "ready_for_review");
  assert.equal(canAdvanceFrom(authorized, "verify"), true);
});

test("transcript tells the server the safety boundaries in business language", () => {
  const transcript = buildOnboardingTranscript({
    ...EMPTY_PASSPORT_SESSION,
    identity,
    operatingNotes: "We manage condominiums and prepare a monthly verification pack.",
  });
  assert.match(transcript, /External communications require human approval/i);
  assert.match(transcript, /Payments and refunds require owner approval/i);
  assert.match(transcript, /legal notices, fines, contracts, budget changes/i);
});

test("transcript carries the selected invoice review path without promoting it", () => {
  const transcript = buildOnboardingTranscript({
    ...EMPTY_PASSPORT_SESSION,
    identity,
    documentBranding: {
      ...EMPTY_PASSPORT_SESSION.documentBranding,
      mode: "reference_invoice",
      status: "pending_review",
      reference_evidence_names: ["invoice-template.pdf"],
    },
  });
  assert.match(transcript, /review the supplied existing invoice or template/i);
  assert.match(transcript, /invoice-template\.pdf/);
});

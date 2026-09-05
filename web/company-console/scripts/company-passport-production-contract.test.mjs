import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const webRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const repoRoot = path.resolve(webRoot, "../..");
const read = (relative) => fs.readFileSync(path.join(repoRoot, relative), "utf8");

const migration = read("migrations/20260814010000__company_passport_commissioning.sql");
const brandingMigration = read("migrations/20260902030000__company_passport_document_branding.sql");
const grantsMigration = read("migrations/20260814040000__company_passport_runtime_grants.sql");
const normalizedGrants = grantsMigration.replace(/\s+/g, " ");
const passportApi = read("src/company_os/http_company_passport.rs");
const onboarding = read("src/company_os/http_onboarding.rs");
const component = read("web/company-console/app/components/workspace/CompanyPassportOnboarding.tsx");
const worker = read("src/company_os/http_ops.rs");
const packs = JSON.parse(read("config/company-passport-industry-packs.v1.json"));

test("Passport persistence is versioned and receipts are append-only", () => {
  assert.match(migration, /company_passport_sessions/);
  assert.match(migration, /version bigint NOT NULL/);
  assert.match(migration, /company_passport_evidence/);
  assert.match(migration, /company_passport_receipts_append_only/);
  assert.match(passportApi, /passport_version_conflict/);
  assert.match(passportApi, /previous_hash/);
  assert.match(passportApi, /receipt_hash/);
  assert.match(passportApi, /SELECT id FROM company_passport_sessions WHERE id=\$1 FOR UPDATE/);
  assert.doesNotMatch(passportApi, /company_passport_receipts[\s\S]{0,160}FOR UPDATE/);
});

test("Passport persists the invoice starting point without treating it as an override", () => {
  assert.match(brandingMigration, /document_branding_request jsonb/);
  assert.match(brandingMigration, /company_os\.document_branding_request\.v1/);
  assert.match(passportApi, /sanitize_document_branding_request/);
  assert.match(onboarding, /company_metadata_from_passport/);
  assert.match(onboarding, /DOCUMENT_BRANDING_REQUEST_METADATA_KEY/);
  assert.match(read("src/company_os/workspace_catalog.rs"), /company_default_adapted/);
});

test("Passport database grants are least-privilege and onboarding-scoped", () => {
  assert.ok(normalizedGrants.includes("GRANT SELECT, INSERT, UPDATE ON TABLE public.company_passport_sessions TO hsm_company_runtime"));
  assert.ok(normalizedGrants.includes("GRANT SELECT, INSERT, DELETE ON TABLE public.company_passport_evidence TO hsm_company_runtime"));
  assert.ok(normalizedGrants.includes("GRANT SELECT, INSERT ON TABLE public.company_passport_receipts TO hsm_company_runtime"));
  assert.match(grantsMigration, /FROM hsm_company_executor, hsm_company_reconciler/);
  assert.ok(!normalizedGrants.includes("GRANT SELECT, INSERT, UPDATE ON TABLE public.company_passport_receipts"));
  assert.ok(!normalizedGrants.includes("GRANT SELECT, INSERT, DELETE ON TABLE public.company_passport_receipts"));
});

test("evidence extraction is bounded, validated, hashed, and server-side", () => {
  assert.match(passportApi, /MAX_EVIDENCE_BYTES: usize = 5 \* 1024 \* 1024/);
  assert.match(passportApi, /validate_openxml/);
  assert.match(passportApi, /Office archive expands beyond 32 MB/);
  assert.match(passportApi, /invalid PDF signature/);
  assert.match(passportApi, /Sha256::digest/);
  assert.match(passportApi, /extract_document_bytes/);
  assert.match(passportApi, /ON CONFLICT\(session_id, sha256\) DO NOTHING/);
  assert.doesNotMatch(passportApi, /ON CONFLICT\(session_id, sha256\) DO UPDATE/);
  assert.match(component, /\/evidence/);
  assert.match(component, /form\.append\("version"/);
});

test("server owns safe normalization and commissioning freshness refusal", () => {
  for (const action of ["send_message", "refund", "fine", "legal_notice", "contract", "update_budget", "access_change", "cut_lock"]) {
    assert.match(onboarding, new RegExp(`"${action}"`));
  }
  assert.match(onboarding, /normalize_onboarding_draft/);
  assert.match(onboarding, /connector_freshness_blockers/);
  assert.match(onboarding, /commissioning_refused/);
  assert.match(onboarding, /durable_passport_required/);
  assert.doesNotMatch(read("web/company-console/app/components/OnboardingWizard.tsx"), /Approve all/);
  assert.doesNotMatch(onboarding, /if t\.contains\("urgent"\)[\s\S]{0,180}for w in &mut workflows/);
});

test("browser treats local storage as recovery and commissions by durable session version", () => {
  assert.match(component, /SERVER_SESSION_KEY/);
  assert.match(component, /\/api\/company\/passports/);
  assert.match(component, /session_id: passportIdRef\.current/);
  assert.match(component, /session_version: durableVersion/);
  assert.match(component, /offline recovery copy/);
});

test("industry packs are versioned, curated, and non-duplicated", () => {
  assert.equal(packs.schema_version, 1);
  assert.ok(packs.packs.length >= 4);
  assert.equal(new Set(packs.packs.map((pack) => pack.id)).size, packs.packs.length);
  assert.ok(packs.packs.every((pack) => Number.isInteger(pack.version) && pack.version > 0));
  assert.ok(packs.packs.every((pack) => pack.workflows.length && pack.default_controls.length));
});

test("industry packs carry a starter roster bound to hireable templates and pack workflows", () => {
  const templates = read("web/company-console/app/lib/agent-templates.ts");
  const templateIds = [...templates.matchAll(/^\s{4}id: "([a-z]+)",$/gm)].map((m) => m[1]);
  assert.ok(templateIds.length >= 8);
  for (const pack of packs.packs) {
    assert.ok(Array.isArray(pack.starter_roster) && pack.starter_roster.length >= 3, `${pack.id} needs a starter roster`);
    const rosterIds = pack.starter_roster.map((agent) => agent.template_id);
    assert.equal(new Set(rosterIds).size, rosterIds.length, `${pack.id} roster has duplicate templates`);
    for (const agent of pack.starter_roster) {
      assert.ok(templateIds.includes(agent.template_id), `${pack.id}/${agent.template_id} is not a hireable template`);
      assert.ok(pack.workflows.includes(agent.workflow), `${pack.id}/${agent.template_id} workflow "${agent.workflow}" is not a pack workflow`);
      assert.ok(agent.title && agent.purpose, `${pack.id}/${agent.template_id} needs title and purpose`);
      assert.ok(Array.isArray(agent.suggested_connectors), `${pack.id}/${agent.template_id} needs suggested_connectors`);
      assert.ok(agent.capabilities && agent.briefing, `${pack.id}/${agent.template_id} needs capabilities and briefing so the server can hire it without console templates`);
    }
  }
});

test("Gestion Velora has a dedicated coordinated operating roster", () => {
  const pack = packs.packs.find((candidate) => candidate.id === "gestion_velora");
  assert.ok(pack, "Gestion Velora pack must be present");
  assert.equal(pack.reference_implementation, "Gestion Velora");
  assert.deepEqual(
    pack.starter_roster.map((agent) => agent.template_id),
    ["vera", "rin", "jordan", "nova", "clara", "alex", "sofia", "elise", "sentinel"],
  );
  assert.ok(pack.workflows.includes("portfolio operating review"));
  assert.ok(pack.workflows.includes("compliance & document stewardship"));
  assert.ok(pack.workflows.includes("leasing & rental operations"));
  assert.ok(pack.workflows.includes("growth & partnerships"));
  assert.ok(pack.workflows.includes("control & verification"));
  assert.ok(pack.default_controls.includes("external communications require approval"));
  assert.ok(pack.default_controls.includes("payments require approval"));
  assert.ok(pack.default_controls.includes("fines and legal notices are blocked"));
  assert.ok(pack.default_controls.includes("budget and access changes are blocked"));
  assert.match(pack.first_task.description, /portfolio operating baseline/i);
});

test("every pack's first task runs without any connector", () => {
  for (const pack of packs.packs) {
    assert.ok(pack.first_task?.title && pack.first_task?.description, `${pack.id} needs a first task`);
    assert.deepEqual(pack.first_task.requires_connectors, [], `${pack.id} first task must not depend on connectors`);
  }
});

test("global optional-worker off switch gates previously unconditional workers", () => {
  assert.match(worker, /HSM_OPTIONAL_BACKGROUND_WORKERS/);
  assert.match(worker, /HSM_AUTOMATION_WORKER/);
  assert.match(worker, /HSM_NATIVE_WORKER_RECLAIMER/);
  assert.match(worker, /HSM_OAUTH_REFRESH_WORKER/);
});

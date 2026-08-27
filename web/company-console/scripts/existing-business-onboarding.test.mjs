import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const passport = await import("../app/lib/company-passport.ts");

function selectedFolder() {
  return [
    { name: "pack.yaml", size: 1_200, type: "text/yaml", webkitRelativePath: "Gestion Velora/pack.yaml" },
    { name: "customers.csv", size: 24_000, type: "text/csv", webkitRelativePath: "Gestion Velora/operations/customers.csv" },
    { name: "leases.pdf", size: 510_000, type: "application/pdf", webkitRelativePath: "Gestion Velora/documents/leases.pdf" },
    { name: ".env", size: 180, type: "text/plain", webkitRelativePath: "Gestion Velora/.env" },
  ];
}

test("selected business folders produce a bounded local-only Passport preview", () => {
  assert.ok(passport.summarizeExistingBusinessFolder, "folder preview summarizer must exist");
  const preview = passport.summarizeExistingBusinessFolder(selectedFolder());

  assert.equal(preview.rootName, "Gestion Velora");
  assert.equal(preview.suggestedCompanyName, "Gestion Velora");
  assert.equal(preview.fileCount, 4);
  assert.equal(preview.totalBytes, 535_380);
  assert.equal(preview.authoritative, false);
  assert.equal(preview.uploaded, false);
  assert.ok(preview.signals.includes("company_pack"));
  assert.ok(preview.signals.includes("customer_data"));
  assert.ok(preview.signals.includes("business_documents"));
  assert.ok(!preview.visibleFiles.some((file) => file.toLowerCase().includes(".env")), "secret-shaped paths stay out of the preview");
});

test("import review recommends structure while keeping duplicates and risks explicit", () => {
  assert.ok(passport.buildExistingBusinessImportReview, "deep import-review planner must exist");
  const review = passport.buildExistingBusinessImportReview({
    files: selectedFolder(),
    companies: [{
      id: "083b7e62-ff0b-47aa-9c89-bf9e09ffd883",
      slug: "gestion-velora",
      display_name: "Gestion Velora Inc.",
      created_at: "2026-01-01T00:00:00Z",
    }],
  });

  assert.equal(review.schema, "hsm.company_os.existing_business_import_review.v1");
  assert.equal(review.authoritative, false);
  assert.equal(review.identity.companyName, "Gestion Velora");
  assert.equal(review.identity.industry, "Property management");
  assert.deepEqual(review.duplicates.map((match) => match.companyId), ["083b7e62-ff0b-47aa-9c89-bf9e09ffd883"]);
  assert.ok(review.categories.some((category) => category.id === "customer_records" && category.fileCount === 1));
  assert.ok(review.categories.some((category) => category.id === "legal_property" && category.fileCount === 1));
  assert.equal(review.risks.secretFileCount, 1);
  assert.ok(review.risks.personalDataFileCount >= 1);
  assert.ok(review.files.some((file) => file.risk === "secret" && file.selectable === false && file.displayPath === "[sensitive path hidden]"));
  assert.ok(review.proposedWorkflows.some((workflow) => workflow.id === "customer_request_intake"));
  assert.ok(review.proposedPolicies.some((policy) => policy.id === "personal_data_review"));
  assert.ok(review.approvalBlockers.includes("duplicate_disposition_required"));
  assert.ok(review.approvalBlockers.includes("file_selection_required"));
  assert.equal(review.rollback.strategy, "remove_imported_evidence");
  assert.equal(review.rollback.availableAfterImport, true);

  const oversizedSelection = Array.from({ length: 101 }, (_, index) => ({
    name: `document-${index}.txt`,
    size: 10,
    type: "text/plain",
    webkitRelativePath: `Acme/document-${index}.txt`,
  }));
  const limited = passport.buildExistingBusinessImportReview({
    files: oversizedSelection,
    selectedSourceIndexes: oversizedSelection.map((_, index) => index),
    commissioningApproved: true,
  });
  assert.ok(limited.approvalBlockers.includes("file_selection_limit_exceeded"));
});

test("extraction preview reads only explicitly selected local text and redacts personal values", async () => {
  assert.ok(passport.previewExistingBusinessExtraction, "explicit extraction preview must exist");
  const files = selectedFolder().map((file) => ({
    ...file,
    text: async () => file.name === "customers.csv"
      ? "name,email,phone\nAlice,alice@example.com,+1 514 555 0199"
      : "not selected",
  }));
  const review = passport.buildExistingBusinessImportReview({
    files,
    selectedSourceIndexes: [1, 2, 3],
    duplicateDisposition: "separate_company",
    commissioningApproved: true,
  });
  const extraction = await passport.previewExistingBusinessExtraction({ files, review });

  assert.deepEqual(extraction.map((item) => item.sourceIndex), [1, 2], "blocked secret files never cross the preview seam");
  assert.equal(extraction[0].status, "local_preview");
  assert.doesNotMatch(extraction[0].snippet, /alice@example\.com|514 555 0199/);
  assert.match(extraction[0].snippet, /\[redacted email\]|\[redacted phone\]/);
  assert.equal(extraction[1].status, "server_after_approval");
  assert.equal(extraction[1].snippet, null);
  assert.equal(review.approvalBlockers.length, 0);
});

test("create-new planning prefills identity without importing or activating anything", () => {
  assert.ok(passport.planExistingBusinessOnboarding, "three-way onboarding planner must exist");
  const preview = passport.summarizeExistingBusinessFolder(selectedFolder());
  const plan = passport.planExistingBusinessOnboarding({ choice: "create_new", preview });

  assert.equal(plan.ok, true);
  assert.equal(plan.nextStep, "passport_identity");
  assert.equal(plan.suggestedCompanyName, "Gestion Velora");
  assert.equal(plan.requiresVerifiedBinding, false);
  assert.equal(plan.mutatesTenant, false);
  assert.equal(plan.importsFiles, false);
});

test("link-existing planning requires an explicit company and server verification", () => {
  assert.ok(passport.planExistingBusinessOnboarding, "three-way onboarding planner must exist");
  const preview = passport.summarizeExistingBusinessFolder(selectedFolder());
  const missing = passport.planExistingBusinessOnboarding({ choice: "link_existing", preview });
  assert.equal(missing.ok, false);
  assert.equal(missing.reason, "existing_company_required");

  const linked = passport.planExistingBusinessOnboarding({
    choice: "link_existing",
    preview,
    companyId: "083b7e62-ff0b-47aa-9c89-bf9e09ffd883",
  });
  assert.equal(linked.ok, true);
  assert.equal(linked.nextStep, "verify_company_binding");
  assert.equal(linked.requiresVerifiedBinding, true);
  assert.equal(linked.mutatesTenant, false);
});

test("context-only planning never creates, links, activates, or imports a tenant", () => {
  assert.ok(passport.planExistingBusinessOnboarding, "three-way onboarding planner must exist");
  const preview = passport.summarizeExistingBusinessFolder(selectedFolder());
  const plan = passport.planExistingBusinessOnboarding({ choice: "context_only", preview });

  assert.equal(plan.ok, true);
  assert.equal(plan.nextStep, "local_metadata_preview");
  assert.equal(plan.requiresVerifiedBinding, false);
  assert.equal(plan.mutatesTenant, false);
  assert.equal(plan.importsFiles, false);
});

test("only create-new can advance an imported folder into Passport commissioning", () => {
  const preview = passport.summarizeExistingBusinessFolder(selectedFolder());
  const identity = {
    companyName: "Gestion Velora",
    industry: "property_management",
    primaryLocation: "Montreal, QC",
    preferredLocale: "en-CA",
    ownerName: "Owner",
    ownerEmail: "owner@example.test",
  };
  const session = (choice, extra = {}) => ({
    ...passport.EMPTY_PASSPORT_SESSION,
    mode: "import",
    identity,
    existingBusiness: { choice, preview, ...extra },
  });

  assert.equal(passport.canAdvanceFrom(session("create_new"), "identity"), false);
  assert.equal(passport.canAdvanceFrom(session("create_new", {
    importReceipt: {
      schema: "hsm.company_os.existing_business_import_receipt.v1",
      status: "approved",
      receiptHash: "receipt-hash",
      reviewDigest: "review-digest",
      evidenceIds: ["evidence-id"],
      approvedAt: "2026-08-23T00:00:00Z",
      rollbackAvailable: true,
    },
  }), "identity"), true);
  assert.equal(
    passport.canAdvanceFrom(session("link_existing", { linkedCompanyId: "083b7e62-ff0b-47aa-9c89-bf9e09ffd883", bindingVerified: true }), "identity"),
    false,
  );
  assert.equal(passport.canAdvanceFrom(session("context_only"), "identity"), false);
});

test("Company Passport exposes folder preview and three explicit non-authoritative branches", () => {
  const component = readFileSync(new URL("../app/components/workspace/CompanyPassportOnboarding.tsx", import.meta.url), "utf8");

  assert.match(component, /data-testid="existing-business-onboarding"/);
  assert.match(component, /webkitdirectory/);
  assert.match(component, /Link an existing company/);
  assert.match(component, /Create a new company/);
  assert.match(component, /Use as local context only/);
  assert.match(component, /summarizeExistingBusinessFolder/);
  assert.match(component, /planExistingBusinessOnboarding/);
  assert.match(component, /method:\s*"PATCH"[\s\S]*\/api\/governance-session/);
  assert.match(component, /Folder evidence is not company authority/);
  assert.match(component, /No files have been uploaded/);
  assert.match(component, /Metadata preview is ready/);
  assert.match(component, /does not attach the folder or its files to model context/);
  assert.match(component, /Suggested company identity/);
  assert.match(component, /Possible existing company/);
  assert.match(component, /Document categories/);
  assert.match(component, /Secret & personal-data review/);
  assert.match(component, /Preview selected extraction/);
  assert.match(component, /Proposed workflows & policies/);
  assert.match(component, /Explicit commissioning approval/);
  assert.match(component, /Approve selective ingestion/);
  assert.match(component, /Rollback imported evidence/);
  assert.match(component, /import-review[\s\S]*method:\s*"POST"/);
  assert.match(component, /import-review[\s\S]*method:\s*"DELETE"/);
});

test("durable Passport import review owns approval receipts and rollback", () => {
  const backend = readFileSync(new URL("../../../src/company_os/http_company_passport.rs", import.meta.url), "utf8");
  const onboarding = readFileSync(new URL("../../../src/company_os/http_onboarding.rs", import.meta.url), "utf8");
  const migration = readFileSync(new URL("../../../migrations/20260823010000__company_passport_existing_business_import.sql", import.meta.url), "utf8");

  assert.match(backend, /passports\/:session_id\/import-review/);
  assert.match(backend, /post\(approve_import_review\).*delete\(rollback_import_review\)/s);
  assert.match(backend, /import_review_approved/);
  assert.match(backend, /import_rolled_back/);
  assert.match(backend, /existing_business_draft/);
  assert.match(backend, /existing_business_import/);
  assert.match(backend, /"created": evidence_created/);
  assert.match(backend, /"rollbackEvidenceIds": rollback_evidence_ids/);
  assert.match(backend, /get\("rollbackEvidenceIds"\)/);
  assert.match(onboarding, /existing_business_import/);
  assert.match(onboarding, /import review approval is missing/i);
  assert.match(onboarding, /Import review changed after approval/);
  assert.match(onboarding, /reviewDigest/);
  assert.match(migration, /ADD COLUMN IF NOT EXISTS existing_business_draft jsonb/);
  assert.match(migration, /ADD COLUMN IF NOT EXISTS existing_business_import jsonb/);
  assert.match(migration, /import_review_approved/);
  assert.match(migration, /import_rolled_back/);
});

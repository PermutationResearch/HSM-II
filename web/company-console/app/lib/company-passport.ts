export type PassportStageId = "identity" | "evidence" | "operating" | "controls" | "verify";

export type PassportStageState =
  | "not_started"
  | "in_progress"
  | "needs_decision"
  | "ready_for_review"
  | "verified"
  | "blocked";

export type PassportMode = "self_serve" | "assisted" | "import";

export type ExistingBusinessChoice = "link_existing" | "create_new" | "context_only";

export type ExistingBusinessFileMetadata = {
  name: string;
  size: number;
  type?: string;
  webkitRelativePath?: string;
};

export type ExistingBusinessPreview = {
  rootName: string;
  suggestedCompanyName: string;
  fileCount: number;
  totalBytes: number;
  signals: string[];
  visibleFiles: string[];
  authoritative: false;
  uploaded: false;
  truncated: boolean;
};

export type ExistingBusinessSelection = {
  choice: ExistingBusinessChoice;
  preview: ExistingBusinessPreview;
  linkedCompanyId?: string | null;
  bindingVerified?: boolean;
  review?: ExistingBusinessImportReview;
  importReceipt?: ExistingBusinessImportReceipt;
};

export type ExistingBusinessImportReceipt = {
  schema: "hsm.company_os.existing_business_import_receipt.v1";
  status: "approved" | "rolled_back";
  receiptHash: string;
  rollbackReceiptHash?: string;
  reviewDigest: string;
  evidenceIds: string[];
  approvedAt: string;
  rolledBackAt?: string;
  rollbackAvailable: boolean;
};

export type ExistingBusinessDuplicateDisposition = "link_existing" | "separate_company" | "unresolved";

export type ExistingBusinessImportFile = {
  sourceIndex: number;
  displayPath: string;
  name: string;
  size: number;
  category: ExistingBusinessDocumentCategoryId;
  risk: "secret" | "personal_data" | "financial" | null;
  extractable: boolean;
  selectable: boolean;
  selected: boolean;
  extraction: "local_text_preview" | "server_after_approval" | "unsupported";
};

export type ExistingBusinessDocumentCategoryId =
  | "company_configuration"
  | "customer_records"
  | "financial_records"
  | "legal_property"
  | "operating_guidance"
  | "software_workspace"
  | "general_documents";

export type ExistingBusinessImportReview = {
  schema: "hsm.company_os.existing_business_import_review.v1";
  authoritative: false;
  identity: {
    companyName: string;
    industry: string | null;
    primaryLocation: null;
    evidence: string[];
  };
  duplicates: Array<{
    companyId: string;
    displayName: string;
    slug: string;
    match: "normalized_name";
  }>;
  categories: Array<{
    id: ExistingBusinessDocumentCategoryId;
    label: string;
    fileCount: number;
    totalBytes: number;
  }>;
  risks: {
    secretFileCount: number;
    personalDataFileCount: number;
    financialFileCount: number;
  };
  files: ExistingBusinessImportFile[];
  proposedWorkflows: Array<{ id: string; title: string; rationale: string }>;
  proposedPolicies: Array<{ id: string; title: string; decisionMode: "blocked" | "human_approval"; rationale: string }>;
  duplicateDisposition: ExistingBusinessDuplicateDisposition;
  commissioningApproved: boolean;
  approvalBlockers: string[];
  rollback: {
    strategy: "remove_imported_evidence";
    availableAfterImport: true;
    effect: string;
  };
};

export type ExistingBusinessExtractionPreview = {
  sourceIndex: number;
  displayPath: string;
  status: "local_preview" | "server_after_approval" | "preview_failed";
  snippet: string | null;
};

export type ExistingBusinessPlan = {
  ok: boolean;
  choice: ExistingBusinessChoice;
  nextStep: "passport_identity" | "verify_company_binding" | "local_metadata_preview";
  suggestedCompanyName: string;
  companyId: string | null;
  requiresVerifiedBinding: boolean;
  mutatesTenant: false;
  importsFiles: false;
  reason?: "folder_required" | "existing_company_required";
};

export type PassportIdentity = {
  companyName: string;
  industry: string;
  primaryLocation: string;
  preferredLocale: "en-CA" | "fr-CA";
  ownerName: string;
  ownerEmail: string;
  /** Optional invoice-facing identity; owner contact is not reused as billing contact. */
  legalName?: string;
  invoiceDisplayName?: string;
  website?: string;
  billingEmail?: string;
};

export type DocumentBrandingMode = "baseline_adapted" | "reference_invoice" | "describe_preferred_format";

export type DocumentBrandingRequest = {
  schema: "company_os.document_branding_request.v1";
  mode: DocumentBrandingMode;
  status: "ready" | "pending_review";
  base_format: "gestion_velora";
  notes: string;
  reference_evidence_names: string[];
};

export type PassportDecisionMode = "draft_only" | "human_approval" | "blocked";

export type PassportDecisions = {
  externalMessages: PassportDecisionMode;
  paymentsAndRefunds: PassportDecisionMode;
  legalAndFines: PassportDecisionMode;
  budgetChanges: PassportDecisionMode;
  connectorAccess: "read_only" | "read_and_draft";
};

export type OnboardingGate = {
  id: string;
  label: string;
  required: boolean;
  satisfied: boolean;
  evidence_hint: string;
};

export type PassportWorkflow = {
  title: string;
  owner_role: string;
  priority: string;
  sla_target: string;
  approval: string;
};

export type PassportPolicy = {
  action_type: string;
  risk_level: string;
  decision_mode: string;
  amount_min?: number | null;
  amount_max?: number | null;
  approver_role: string;
};

export type PassportDraft = {
  company_name: string;
  industry: string;
  vertical_template: string;
  pack_contract_id: string;
  workflows: PassportWorkflow[];
  policy_rules: PassportPolicy[];
  kpi_gates?: OnboardingGate[];
  risk_gates?: OnboardingGate[];
  missing_critical_items: string[];
  confidence_by_field: Record<string, number>;
};

export type StagedEvidence = {
  id: string;
  name: string;
  size: number;
  kind: string;
  status: "staged" | "read" | "needs_server_extraction" | "pending" | "extracted" | "failed";
  sha256?: string;
  engine?: string | null;
  failureCode?: string | null;
};

export type PassportSourceFreshness = {
  name: string;
  required: boolean;
  maxAgeMinutes: number;
  evidenceId?: string;
};

export type PassportSession = {
  mode: PassportMode;
  currentStage: PassportStageId;
  identity: PassportIdentity;
  operatingNotes: string;
  evidence: StagedEvidence[];
  extractedText: string;
  draft: PassportDraft | null;
  decisions: PassportDecisions;
  authorityConfirmed: boolean;
  changeSetConfirmed: boolean;
  sourceFreshness?: PassportSourceFreshness[];
  industryPackId?: string;
  industryPackVersion?: number;
  existingBusiness?: ExistingBusinessSelection;
  documentBranding: DocumentBrandingRequest;
};

export const PASSPORT_STAGES: Array<{ id: PassportStageId; label: string; shortLabel: string }> = [
  { id: "identity", label: "Identity", shortLabel: "Identity" },
  { id: "evidence", label: "Evidence", shortLabel: "Evidence" },
  { id: "operating", label: "Operating model", shortLabel: "Operating" },
  { id: "controls", label: "Controls & integrations", shortLabel: "Controls" },
  { id: "verify", label: "Verified go-live", shortLabel: "Go-live" },
];

export const EMPTY_IDENTITY: PassportIdentity = {
  companyName: "",
  industry: "",
  primaryLocation: "",
  preferredLocale: "en-CA",
  ownerName: "",
  ownerEmail: "",
  legalName: "",
  invoiceDisplayName: "",
  website: "",
  billingEmail: "",
};

export const EMPTY_DOCUMENT_BRANDING_REQUEST: DocumentBrandingRequest = {
  schema: "company_os.document_branding_request.v1",
  mode: "baseline_adapted",
  status: "ready",
  base_format: "gestion_velora",
  notes: "",
  reference_evidence_names: [],
};

/** Version of the server-authored industry pack manifest this client understands. */
export const INDUSTRY_PACK_VERSION = 2;

/** Resolve the server-authored starter roster for a company identity. */
export function industryPackId(industry: string, companyName = ""): string {
  const normalizedCompanyName = companyName
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, " ")
    .trim();
  if (normalizedCompanyName === "gestion velora" || normalizedCompanyName === "gestion velora inc") {
    return "gestion_velora";
  }
  const value = industry.toLowerCase();
  if (value.includes("property")) return "property_management";
  if (value.includes("retail") || value.includes("ecommerce")) return "retail_ecommerce";
  if (value.includes("professional")) return "professional_services";
  return "general_business";
}

export const SAFE_DEFAULT_DECISIONS: PassportDecisions = {
  externalMessages: "draft_only",
  paymentsAndRefunds: "human_approval",
  legalAndFines: "blocked",
  budgetChanges: "blocked",
  connectorAccess: "read_and_draft",
};

export const EMPTY_PASSPORT_SESSION: PassportSession = {
  mode: "self_serve",
  currentStage: "identity",
  identity: EMPTY_IDENTITY,
  operatingNotes: "",
  evidence: [],
  extractedText: "",
  draft: null,
  decisions: SAFE_DEFAULT_DECISIONS,
  authorityConfirmed: false,
  changeSetConfirmed: false,
  sourceFreshness: [],
  industryPackVersion: INDUSTRY_PACK_VERSION,
  documentBranding: EMPTY_DOCUMENT_BRANDING_REQUEST,
};

const MAX_EXISTING_BUSINESS_PREVIEW_FILES = 5_000;
const MAX_VISIBLE_PREVIEW_FILES = 12;
const COMPANY_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const SENSITIVE_PATH_SEGMENT = /(^|[._-])(\.env|auth|credential|password|secret|token|private[-_]?key)([._-]|$)/i;
const PERSONAL_DATA_PATH = /(customer|client|contact|crm|tenant|resident|employee|payroll|lease|identity|medical)/i;
const FINANCIAL_PATH = /(invoice|account|ledger|budget|expense|payroll|tax|bank|payment)/i;
const SERVER_EXTRACTABLE_EXTENSION = new Set(["txt", "csv", "pdf", "docx", "xlsx"]);

const CATEGORY_LABELS = {
  company_configuration: "Company configuration",
  customer_records: "Customer records",
  financial_records: "Financial records",
  legal_property: "Legal & property documents",
  operating_guidance: "Policies & procedures",
  software_workspace: "Software workspace",
  general_documents: "General documents",
} satisfies Record<ExistingBusinessDocumentCategoryId, string>;

function normalizedRelativePath(file: ExistingBusinessFileMetadata): string {
  const raw = file.webkitRelativePath?.trim() || file.name.trim();
  const segments = raw.split(/[\\/]+/).filter((segment) => segment && segment !== "." && segment !== "..");
  return segments.join("/");
}

function businessNameFromRoot(rootName: string): string {
  const normalized = rootName
    .replace(/\.[a-z0-9]{1,8}$/i, "")
    .replace(/[_-]+/g, " ")
    .replace(/\s+/g, " ")
    .trim();
  if (!normalized) return "Existing business";
  return normalized
    .split(" ")
    .map((part) => part.length > 1 ? `${part[0]!.toUpperCase()}${part.slice(1)}` : part.toUpperCase())
    .join(" ");
}

function canonicalCompanyName(value: string): string {
  return value
    .toLowerCase()
    .replace(/\b(incorporated|inc|corporation|corp|limited|ltd|llc|company|co)\b/g, " ")
    .replace(/[^a-z0-9]+/g, " ")
    .replace(/\s+/g, " ")
    .trim();
}

function documentCategory(path: string): ExistingBusinessDocumentCategoryId {
  const value = path.toLowerCase();
  if (/(^|\/)(pack\.ya?ml|company[-_. ]passport(?:\.json)?|\.company-os\/)/.test(value)) return "company_configuration";
  if (/(customer|client|contact|crm|tenant|resident)/.test(value)) return "customer_records";
  if (FINANCIAL_PATH.test(value)) return "financial_records";
  if (/(lease|contract|legal|property|building|deed|permit)/.test(value)) return "legal_property";
  if (/(policy|procedure|playbook|sop|handbook)/.test(value)) return "operating_guidance";
  if (/(^|\/)(package\.json|cargo\.toml|pyproject\.toml|\.git\/)|\.(ts|tsx|js|jsx|rs|py|go)$/.test(value)) return "software_workspace";
  return "general_documents";
}

function importFileRisk(path: string): ExistingBusinessImportFile["risk"] {
  if (path.split("/").some((segment) => SENSITIVE_PATH_SEGMENT.test(segment))) return "secret";
  if (PERSONAL_DATA_PATH.test(path)) return "personal_data";
  if (FINANCIAL_PATH.test(path)) return "financial";
  return null;
}

/**
 * Produce one non-authoritative review plan from bounded folder metadata.
 * This interface never reads file contents and never grants tenant authority.
 */
export function buildExistingBusinessImportReview({
  files,
  companies = [],
  selectedSourceIndexes = [],
  duplicateDisposition = "unresolved",
  commissioningApproved = false,
}: {
  files: ArrayLike<ExistingBusinessFileMetadata> | Iterable<ExistingBusinessFileMetadata>;
  companies?: Array<{ id: string; slug: string; display_name: string }>;
  selectedSourceIndexes?: number[];
  duplicateDisposition?: ExistingBusinessDuplicateDisposition;
  commissioningApproved?: boolean;
}): ExistingBusinessImportReview {
  const bounded = Array.from(files).slice(0, MAX_EXISTING_BUSINESS_PREVIEW_FILES);
  const preview = summarizeExistingBusinessFolder(bounded);
  const selected = new Set(selectedSourceIndexes.filter((index) => Number.isInteger(index) && index >= 0));
  const reviewFiles = bounded.map((file, sourceIndex): ExistingBusinessImportFile => {
    const path = normalizedRelativePath(file);
    const risk = importFileRisk(path);
    const extension = file.name.split(".").pop()?.toLowerCase() ?? "";
    const extractable = SERVER_EXTRACTABLE_EXTENSION.has(extension) && file.size > 0 && file.size <= 5 * 1024 * 1024;
    const selectable = risk !== "secret" && extractable;
    return {
      sourceIndex,
      displayPath: risk === "secret" ? "[sensitive path hidden]" : path,
      name: risk === "secret" ? "Sensitive file" : file.name,
      size: Math.max(0, Number.isFinite(file.size) ? file.size : 0),
      category: documentCategory(path),
      risk,
      extractable,
      selectable,
      selected: selectable && selected.has(sourceIndex),
      extraction: extractable
        ? matchesLocalTextPreview(extension) ? "local_text_preview" : "server_after_approval"
        : "unsupported",
    };
  });
  const categoryTotals = new Map<ExistingBusinessDocumentCategoryId, { fileCount: number; totalBytes: number }>();
  for (const file of reviewFiles) {
    const current = categoryTotals.get(file.category) ?? { fileCount: 0, totalBytes: 0 };
    current.fileCount += 1;
    current.totalBytes += file.size;
    categoryTotals.set(file.category, current);
  }
  const categories = [...categoryTotals.entries()].map(([id, totals]) => ({ id, label: CATEGORY_LABELS[id], ...totals }));
  const hasCategory = (id: ExistingBusinessDocumentCategoryId) => categoryTotals.has(id);
  const inferredIndustry = hasCategory("legal_property") ? "Property management"
    : hasCategory("software_workspace") ? "Professional services"
      : hasCategory("customer_records") ? "Professional services"
        : null;
  const normalizedSuggestion = canonicalCompanyName(preview.suggestedCompanyName);
  const duplicates = normalizedSuggestion
    ? companies
      .filter((company) => canonicalCompanyName(company.display_name) === normalizedSuggestion || canonicalCompanyName(company.slug) === normalizedSuggestion)
      .map((company) => ({ companyId: company.id, displayName: company.display_name, slug: company.slug, match: "normalized_name" as const }))
    : [];
  const proposedWorkflows: ExistingBusinessImportReview["proposedWorkflows"] = [];
  if (hasCategory("customer_records")) proposedWorkflows.push({ id: "customer_request_intake", title: "Customer request intake", rationale: "Customer-shaped records were detected." });
  if (hasCategory("legal_property")) proposedWorkflows.push({ id: "property_document_review", title: "Property document review", rationale: "Lease, property, or legal documents were detected." });
  if (hasCategory("financial_records")) proposedWorkflows.push({ id: "financial_review", title: "Financial review", rationale: "Financial records were detected." });
  if (hasCategory("operating_guidance")) proposedWorkflows.push({ id: "procedure_review", title: "Procedure review", rationale: "Policies or operating guidance were detected." });
  const proposedPolicies: ExistingBusinessImportReview["proposedPolicies"] = [
    { id: "secret_material_block", title: "Block secret material", decisionMode: "blocked", rationale: "Secret-shaped files are excluded from ingestion." },
  ];
  if (reviewFiles.some((file) => file.risk === "personal_data")) {
    proposedPolicies.push({ id: "personal_data_review", title: "Review personal data", decisionMode: "human_approval", rationale: "Customer, tenant, employee, or identity-shaped files require explicit selection." });
  }
  if (reviewFiles.some((file) => file.risk === "financial")) {
    proposedPolicies.push({ id: "financial_data_review", title: "Review financial data", decisionMode: "human_approval", rationale: "Financial records require explicit selection." });
  }
  const approvalBlockers: string[] = [];
  const selectedFileCount = reviewFiles.filter((file) => file.selected).length;
  if (duplicates.length && duplicateDisposition === "unresolved") approvalBlockers.push("duplicate_disposition_required");
  if (!selectedFileCount) approvalBlockers.push("file_selection_required");
  if (selectedFileCount > 100) approvalBlockers.push("file_selection_limit_exceeded");
  if (!commissioningApproved) approvalBlockers.push("commissioning_approval_required");
  return {
    schema: "hsm.company_os.existing_business_import_review.v1",
    authoritative: false,
    identity: {
      companyName: preview.suggestedCompanyName,
      industry: inferredIndustry,
      primaryLocation: null,
      evidence: ["selected_folder_name", ...categories.map((category) => `category:${category.id}`)],
    },
    duplicates,
    categories,
    risks: {
      secretFileCount: reviewFiles.filter((file) => file.risk === "secret").length,
      personalDataFileCount: reviewFiles.filter((file) => file.risk === "personal_data").length,
      financialFileCount: reviewFiles.filter((file) => file.risk === "financial").length,
    },
    files: reviewFiles,
    proposedWorkflows,
    proposedPolicies,
    duplicateDisposition,
    commissioningApproved,
    approvalBlockers,
    rollback: {
      strategy: "remove_imported_evidence",
      availableAfterImport: true,
      effect: "Remove evidence imported by this approval and append a rollback receipt; never delete the source folder.",
    },
  };
}

function matchesLocalTextPreview(extension: string): boolean {
  return extension === "txt" || extension === "csv";
}

function redactLocalExtractionPreview(value: string): string {
  return value
    .replace(/[A-Z0-9._%+-]+@[A-Z0-9.-]+\.[A-Z]{2,}/gi, "[redacted email]")
    .replace(/(?:\+?\d[\d\s().-]{7,}\d)/g, "[redacted phone]")
    .replace(/\b(api[_-]?key|token|password|secret)\s*[:=]\s*[^\s,;]+/gi, "$1=[redacted]");
}

/**
 * Read only the text files the operator explicitly selected in a review.
 * Binary documents remain server-planned and nothing is uploaded here.
 */
export async function previewExistingBusinessExtraction({
  files,
  review,
}: {
  files: ArrayLike<ExistingBusinessFileMetadata & { text?: () => Promise<string> }> | Iterable<ExistingBusinessFileMetadata & { text?: () => Promise<string> }>;
  review: ExistingBusinessImportReview;
}): Promise<ExistingBusinessExtractionPreview[]> {
  const available = Array.from(files).slice(0, MAX_EXISTING_BUSINESS_PREVIEW_FILES);
  const selected = review.files.filter((file) => file.selected && file.selectable && file.risk !== "secret");
  const output: ExistingBusinessExtractionPreview[] = [];
  for (const planned of selected) {
    const source = available[planned.sourceIndex];
    if (!source) continue;
    if (planned.extraction !== "local_text_preview") {
      output.push({ sourceIndex: planned.sourceIndex, displayPath: planned.displayPath, status: "server_after_approval", snippet: null });
      continue;
    }
    const readText = source.text;
    if (!readText) {
      output.push({ sourceIndex: planned.sourceIndex, displayPath: planned.displayPath, status: "preview_failed", snippet: null });
      continue;
    }
    try {
      const text = await readText();
      output.push({
        sourceIndex: planned.sourceIndex,
        displayPath: planned.displayPath,
        status: "local_preview",
        snippet: redactLocalExtractionPreview(text).slice(0, 2_000),
      });
    } catch {
      output.push({ sourceIndex: planned.sourceIndex, displayPath: planned.displayPath, status: "preview_failed", snippet: null });
    }
  }
  return output;
}

/**
 * Build a metadata-only preview from a folder the browser operator selected.
 * No file is read or uploaded here, and the result is never tenant authority.
 */
export function summarizeExistingBusinessFolder(
  files: ArrayLike<ExistingBusinessFileMetadata> | Iterable<ExistingBusinessFileMetadata>,
): ExistingBusinessPreview {
  const allFiles = Array.from(files);
  const bounded = allFiles.slice(0, MAX_EXISTING_BUSINESS_PREVIEW_FILES);
  const paths = bounded.map(normalizedRelativePath).filter(Boolean);
  const rootName = paths[0]?.split("/")[0] ?? "Existing business";
  const searchable = paths.join("\n").toLowerCase();
  const signals = new Set<string>();
  if (/(^|\/)(pack\.ya?ml|company[-_. ]passport(?:\.json)?|\.company-os\/)/m.test(searchable)) signals.add("company_pack");
  if (/(customer|client|contact|crm).*(\.csv|\.xlsx?|\.json)/m.test(searchable)) signals.add("customer_data");
  if (/\.(pdf|docx?|xlsx?|csv|odt|ods)$/m.test(searchable)) signals.add("business_documents");
  if (/(invoice|account|ledger|budget|expense|payroll)/m.test(searchable)) signals.add("financial_records");
  if (/(policy|procedure|playbook|sop)/m.test(searchable)) signals.add("operating_guidance");
  if (/(^|\/)(package\.json|cargo\.toml|pyproject\.toml|\.git\/)/m.test(searchable)) signals.add("software_workspace");

  return {
    rootName,
    suggestedCompanyName: businessNameFromRoot(rootName),
    fileCount: bounded.length,
    totalBytes: bounded.reduce((sum, file) => sum + Math.max(0, Number.isFinite(file.size) ? file.size : 0), 0),
    signals: [...signals],
    visibleFiles: paths
      .filter((path) => !path.split("/").some((segment) => SENSITIVE_PATH_SEGMENT.test(segment)))
      .slice(0, MAX_VISIBLE_PREVIEW_FILES),
    authoritative: false,
    uploaded: false,
    truncated: allFiles.length > bounded.length,
  };
}

/** Pure decision planner. Side effects belong to the verified Passport/session adapters. */
export function planExistingBusinessOnboarding({
  choice,
  preview,
  companyId,
}: {
  choice: ExistingBusinessChoice;
  preview: ExistingBusinessPreview;
  companyId?: string | null;
}): ExistingBusinessPlan {
  const base = {
    choice,
    suggestedCompanyName: preview.suggestedCompanyName,
    companyId: null,
    requiresVerifiedBinding: false,
    mutatesTenant: false,
    importsFiles: false,
  } as const;
  if (preview.fileCount === 0) {
    return { ...base, ok: false, nextStep: "passport_identity", reason: "folder_required" };
  }
  if (choice === "link_existing") {
    const normalizedCompanyId = companyId?.trim().toLowerCase() ?? "";
    if (!COMPANY_ID.test(normalizedCompanyId)) {
      return { ...base, ok: false, nextStep: "verify_company_binding", reason: "existing_company_required" };
    }
    return {
      ...base,
      ok: true,
      companyId: normalizedCompanyId,
      nextStep: "verify_company_binding",
      requiresVerifiedBinding: true,
    };
  }
  if (choice === "context_only") {
    return { ...base, ok: true, nextStep: "local_metadata_preview" };
  }
  return { ...base, ok: true, nextStep: "passport_identity" };
}

const EXTERNAL_MESSAGE_ACTIONS = new Set(["send_message", "send_email", "resident_message", "publish_notice"]);
const PAYMENT_ACTIONS = new Set(["payment", "pay_invoice", "refund", "credit", "chargeback"]);
const LEGAL_ACTIONS = new Set(["fine", "legal_reply", "legal_notice", "contract", "waiver"]);
const BUDGET_ACTIONS = new Set(["update_budget", "change_condo_fees", "change_fees"]);

function policyDecisionFor(action: string, decisions: PassportDecisions): string | null {
  if (EXTERNAL_MESSAGE_ACTIONS.has(action)) {
    return decisions.externalMessages === "blocked" ? "blocked" : "admin_required";
  }
  if (PAYMENT_ACTIONS.has(action)) {
    return decisions.paymentsAndRefunds === "blocked" ? "blocked" : "admin_required";
  }
  if (LEGAL_ACTIONS.has(action)) return "blocked";
  if (BUDGET_ACTIONS.has(action)) return "blocked";
  return null;
}

function policyKey(policy: PassportPolicy): string {
  return [
    policy.action_type.trim().toLowerCase(),
    policy.amount_min ?? "",
    policy.amount_max ?? "",
  ].join(":");
}

function policyDecisionRank(decisionMode: string): number {
  if (decisionMode === "blocked") return 3;
  if (decisionMode === "admin_required") return 2;
  if (decisionMode === "auto") return 1;
  return 0;
}

export function normalizePassportDraft(
  draft: PassportDraft,
  decisions: PassportDecisions = SAFE_DEFAULT_DECISIONS,
): PassportDraft {
  const deduped = new Map<string, PassportPolicy>();
  for (const raw of draft.policy_rules) {
    const action = raw.action_type.trim().toLowerCase();
    if (!action) continue;
    const forcedDecision = policyDecisionFor(action, decisions);
    const normalized: PassportPolicy = {
      ...raw,
      action_type: action,
      decision_mode: forcedDecision ?? raw.decision_mode,
    };
    const key = policyKey(normalized);
    const existing = deduped.get(key);
    if (!existing) {
      deduped.set(key, normalized);
      continue;
    }
    const currentRank = policyDecisionRank(existing.decision_mode);
    const nextRank = policyDecisionRank(normalized.decision_mode);
    if (nextRank > currentRank) deduped.set(key, normalized);
  }

  return {
    ...draft,
    policy_rules: [...deduped.values()],
    workflows: draft.workflows.map((workflow) => ({
      ...workflow,
      approval: workflow.approval === "auto" ? "admin_required" : workflow.approval,
    })),
  };
}

export function identityMissing(identity: PassportIdentity): string[] {
  const missing: string[] = [];
  if (!identity.companyName.trim()) missing.push("company name");
  if (!identity.industry.trim()) missing.push("industry");
  if (!identity.primaryLocation.trim()) missing.push("primary location");
  if (!identity.ownerName.trim()) missing.push("owner or authorized lead");
  if (!/^\S+@\S+\.\S+$/.test(identity.ownerEmail.trim())) missing.push("valid owner email");
  return missing;
}

export function documentBrandingMissing(request: DocumentBrandingRequest): string[] {
  if (request.mode === "reference_invoice" && request.reference_evidence_names.length === 0) {
    return ["existing invoice or template"];
  }
  if (request.mode === "describe_preferred_format" && !request.notes.trim()) {
    return ["preferred invoice format description"];
  }
  return [];
}

export function unsatisfiedRequiredGates(draft: PassportDraft | null): OnboardingGate[] {
  if (!draft) return [];
  return [...(draft.kpi_gates ?? []), ...(draft.risk_gates ?? [])].filter(
    (gate) => gate.required && !gate.satisfied,
  );
}

export function stageState(session: PassportSession, stageId: PassportStageId): PassportStageState {
  if (stageId === "identity") {
    const missing = [...identityMissing(session.identity), ...documentBrandingMissing(session.documentBranding)];
    return missing.length === 0 ? "verified" : session.identity.companyName ? "needs_decision" : "not_started";
  }
  if (stageId === "evidence") {
    if (session.evidence.length > 0 || session.operatingNotes.trim()) return "verified";
    return "not_started";
  }
  if (stageId === "operating") {
    if (!session.draft) return session.operatingNotes.trim() ? "in_progress" : "not_started";
    if (unsatisfiedRequiredGates(session.draft).length || session.draft.missing_critical_items.length) return "needs_decision";
    return "verified";
  }
  if (stageId === "controls") {
    return session.draft ? "ready_for_review" : "not_started";
  }
  if (!session.draft) return "not_started";
  if (!session.authorityConfirmed || !session.changeSetConfirmed) return "needs_decision";
  if (unsatisfiedRequiredGates(session.draft).length || session.draft.missing_critical_items.length) return "blocked";
  return "ready_for_review";
}

export function canAdvanceFrom(session: PassportSession, stageId: PassportStageId): boolean {
  if (stageId === "identity") {
    if (identityMissing(session.identity).length !== 0 || documentBrandingMissing(session.documentBranding).length !== 0) return false;
    if (session.mode !== "import") return true;
    // Linking is complete when its server-owned binding verifies, while
    // context-only deliberately performs no Passport commissioning. Only the
    // explicit create-new branch advances into evidence and eventual creation.
    return session.existingBusiness?.choice === "create_new"
      && session.existingBusiness.preview.fileCount > 0
      && session.existingBusiness.importReceipt?.status === "approved";
  }
  if (stageId === "evidence") return Boolean(session.evidence.length || session.operatingNotes.trim());
  if (stageId === "operating") return Boolean(session.draft);
  if (stageId === "controls") return Boolean(session.draft);
  const draft = session.draft;
  if (!draft) return false;
  return (
    session.authorityConfirmed &&
    session.changeSetConfirmed &&
    !unsatisfiedRequiredGates(draft).length &&
    !draft.missing_critical_items.length
  );
}

export function stageIndex(stageId: PassportStageId): number {
  return Math.max(0, PASSPORT_STAGES.findIndex((stage) => stage.id === stageId));
}

export function nextStage(stageId: PassportStageId): PassportStageId {
  return PASSPORT_STAGES[Math.min(PASSPORT_STAGES.length - 1, stageIndex(stageId) + 1)]!.id;
}

export function previousStage(stageId: PassportStageId): PassportStageId {
  return PASSPORT_STAGES[Math.max(0, stageIndex(stageId) - 1)]!.id;
}

export function humanFileSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function buildOnboardingTranscript(session: PassportSession): string {
  const identity = session.identity;
  const importReview = session.existingBusiness?.review;
  const branding = session.documentBranding;
  const brandingMode = branding.mode === "baseline_adapted"
    ? "use the Gestion Velora invoice baseline adapted to this company"
    : branding.mode === "reference_invoice"
      ? "review the supplied existing invoice or template before changing the format"
      : "review the operator's preferred invoice format description before changing the format";
  return [
    `${identity.companyName} operates in ${identity.industry} from ${identity.primaryLocation}.`,
    `The authorized company lead is ${identity.ownerName}. Preferred locale: ${identity.preferredLocale}.`,
    session.operatingNotes.trim(),
    session.extractedText.trim(),
    session.evidence.length ? `Evidence staged: ${session.evidence.map((item) => item.name).join(", ")}.` : "",
    `Invoice and document branding preference: ${brandingMode}. Base format: ${branding.base_format}.`,
    branding.reference_evidence_names.length
      ? `Invoice references staged for review: ${branding.reference_evidence_names.join(", ")}.`
      : "",
    branding.notes.trim() ? `Preferred invoice format notes: ${branding.notes.trim()}` : "",
    importReview?.proposedWorkflows.length
      ? `Operator-reviewed workflow proposals: ${importReview.proposedWorkflows.map((item) => `${item.title} (${item.rationale})`).join("; ")}.`
      : "",
    importReview?.proposedPolicies.length
      ? `Operator-reviewed policy proposals: ${importReview.proposedPolicies.map((item) => `${item.title} [${item.decisionMode}] (${item.rationale})`).join("; ")}.`
      : "",
    "External communications require human approval before sending.",
    "Payments and refunds require owner approval.",
    "Legal notices, fines, contracts, budget changes, fee changes, and resident commitments are blocked until separately authorized.",
  ]
    .filter(Boolean)
    .join("\n");
}

export function changeSetCounts(draft: PassportDraft | null) {
  if (!draft) return { workflows: 0, policies: 0, controls: 0, exceptions: 0 };
  return {
    workflows: draft.workflows.length,
    policies: draft.policy_rules.length,
    controls: draft.policy_rules.filter((rule) => rule.decision_mode !== "auto").length,
    exceptions: draft.missing_critical_items.length + unsatisfiedRequiredGates(draft).length,
  };
}

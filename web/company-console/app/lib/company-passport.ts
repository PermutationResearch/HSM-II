export type PassportStageId = "identity" | "evidence" | "operating" | "controls" | "verify";

export type PassportStageState =
  | "not_started"
  | "in_progress"
  | "needs_decision"
  | "ready_for_review"
  | "verified"
  | "blocked";

export type PassportMode = "self_serve" | "assisted" | "import";

export type PassportIdentity = {
  companyName: string;
  industry: string;
  primaryLocation: string;
  preferredLocale: "en-CA" | "fr-CA";
  ownerName: string;
  ownerEmail: string;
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
};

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
  industryPackVersion: 1,
};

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

export function unsatisfiedRequiredGates(draft: PassportDraft | null): OnboardingGate[] {
  if (!draft) return [];
  return [...(draft.kpi_gates ?? []), ...(draft.risk_gates ?? [])].filter(
    (gate) => gate.required && !gate.satisfied,
  );
}

export function stageState(session: PassportSession, stageId: PassportStageId): PassportStageState {
  if (stageId === "identity") {
    return identityMissing(session.identity).length === 0 ? "verified" : session.identity.companyName ? "in_progress" : "not_started";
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
  if (stageId === "identity") return identityMissing(session.identity).length === 0;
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
  return [
    `${identity.companyName} operates in ${identity.industry} from ${identity.primaryLocation}.`,
    `The authorized company lead is ${identity.ownerName}. Preferred locale: ${identity.preferredLocale}.`,
    session.operatingNotes.trim(),
    session.extractedText.trim(),
    session.evidence.length ? `Evidence staged: ${session.evidence.map((item) => item.name).join(", ")}.` : "",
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

"use client";

import Link from "next/link";
import { useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  ArrowLeft,
  ArrowRight,
  BadgeCheck,
  Building2,
  Check,
  CheckCircle2,
  ClipboardCheck,
  Copy,
  FileText,
  FolderOpen,
  Languages,
  Loader2,
  LockKeyhole,
  MailCheck,
  RefreshCw,
  ShieldCheck,
  Upload,
  UserRoundCheck,
  Users,
  X,
  type LucideIcon,
} from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Textarea } from "@/app/components/ui/textarea";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import {
  EMPTY_PASSPORT_SESSION,
  INDUSTRY_PACK_VERSION,
  PASSPORT_STAGES,
  buildExistingBusinessImportReview,
  buildOnboardingTranscript,
  canAdvanceFrom,
  changeSetCounts,
  documentBrandingMissing,
  EMPTY_DOCUMENT_BRANDING_REQUEST,
  humanFileSize,
  industryPackId,
  identityMissing,
  nextStage,
  normalizePassportDraft,
  planExistingBusinessOnboarding,
  previewExistingBusinessExtraction,
  previousStage,
  stageIndex,
  stageState,
  summarizeExistingBusinessFolder,
  unsatisfiedRequiredGates,
  type ExistingBusinessChoice,
  type ExistingBusinessExtractionPreview,
  type ExistingBusinessImportReview,
  type ExistingBusinessSelection,
  type DocumentBrandingMode,
  type DocumentBrandingRequest,
  type PassportDraft,
  type PassportIdentity,
  type PassportMode,
  type PassportSession,
  type PassportStageId,
  type PassportStageState,
  type PassportWorkflow,
  type StagedEvidence,
} from "@/app/lib/company-passport";
import type { HsmCompanyRow } from "@/app/lib/hsm-api-types";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonObject } from "@/app/lib/json-value";
import { cn } from "@/app/lib/utils";

const STORAGE_KEY = "company-os-company-passport-draft-v1";
const SERVER_SESSION_KEY = "company-os-company-passport-session-id-v1";

type ApplyReceipt = {
  companyId: string;
  slug: string;
  createdAt: string;
  importedSkills: number;
  ownerPrincipal: string;
  oneTimeToken: string;
  serverReceiptHash: string;
};

type DurablePassportResponse = {
  id: string;
  version: number;
  status: string;
  session: PassportSession;
  error?: string;
  message?: string;
  current?: DurablePassportResponse;
};

const STATUS_META = {
  not_started: { label: "Not started", className: "border-[color:var(--border)] bg-background text-[color:var(--muted-foreground)]" },
  in_progress: { label: "In progress", className: "border-primary/25 bg-primary/[0.06] text-primary" },
  needs_decision: { label: "Needs decision", className: "border-[color:var(--nd-warning)]/30 bg-[color:var(--nd-warning)]/[0.08] text-[color:var(--nd-warning)]" },
  ready_for_review: { label: "Ready for review", className: "border-primary/25 bg-primary/[0.06] text-primary" },
  verified: { label: "Verified", className: "border-[color:var(--nd-success)]/30 bg-[color:var(--nd-success)]/[0.08] text-[color:var(--nd-success)]" },
  blocked: { label: "Blocked", className: "border-destructive/30 bg-destructive/[0.07] text-destructive" },
} satisfies Record<PassportStageState, { label: string; className: string }>;

const MODE_OPTIONS: Array<{
  id: PassportMode;
  title: string;
  description: string;
  icon: LucideIcon;
}> = [
  {
    id: "self_serve",
    title: "Set up my company",
    description: "I will provide the documents and make the company decisions.",
    icon: Building2,
  },
  {
    id: "assisted",
    title: "Set up with a specialist",
    description: "An integration specialist will coordinate evidence and configuration with me.",
    icon: Users,
  },
  {
    id: "import",
    title: "Bring an existing business",
    description: "Review a business folder before selectively bringing evidence into a new Passport.",
    icon: FolderOpen,
  },
];

const INDUSTRIES = ["Property management", "Professional services", "Retail & ecommerce", "Other"] as const;

function industryTemplate(industry: string): string {
  const value = industry.toLowerCase();
  if (value.includes("property")) return "property_management";
  if (value.includes("retail") || value.includes("ecommerce")) return "ecommerce";
  if (value.includes("professional")) return "professional_services";
  if (value.includes("marketing")) return "marketing";
  return "generic_smb";
}

function customerSafeError(cause: unknown): string {
  const message = cause instanceof Error ? cause.message : String(cause);
  if (/unauthorized|operator token|required operator/i.test(message)) {
    return "Company OS could not verify setup authority. Ask your integration specialist to restore access, then try again.";
  }
  if (/failed to fetch|network|connection refused/i.test(message)) {
    return "Company OS is temporarily unreachable. Your Passport is saved; check system health and try again.";
  }
  return message;
}

async function readJsonResponse<T>(response: Response): Promise<T> {
  const text = await response.text();
  if (!text.trim()) {
    // SAFETY: every caller supplies the named response envelope for this endpoint; an empty body is converted to that envelope's error branch.
    return {
      error: `Company OS returned ${response.status} without response details. The backend may need to be restarted after the Passport migration.`,
    } as T;
  }
  try {
    // SAFETY: the endpoint-specific generic is selected at each call site and the decoded JSON is returned unchanged for that contract parser.
    return JSON.parse(text) as T;
  } catch {
    // SAFETY: every caller supplies the named response envelope for this endpoint; malformed JSON is converted to its error branch.
    return { error: `Company OS returned an unreadable response (${response.status}).` } as T;
  }
}

function mergeStoredSession(value: JsonObject | null | undefined): PassportSession {
  if (!isRecordValue(value)) return EMPTY_PASSPORT_SESSION;
  // SAFETY: the persisted object is merged over the complete empty session below, while nested identity, decisions, and evidence are explicitly defaulted.
  const stored = value as Partial<PassportSession>;
  const documentBranding: DocumentBrandingRequest = {
    ...EMPTY_DOCUMENT_BRANDING_REQUEST,
  };
  const storedBranding = isRecordValue(stored.documentBranding) ? stored.documentBranding : null;
  if (storedBranding) {
    if (
      storedBranding.mode === "baseline_adapted"
      || storedBranding.mode === "reference_invoice"
      || storedBranding.mode === "describe_preferred_format"
    ) {
      documentBranding.mode = storedBranding.mode;
    }
    if (storedBranding.status === "ready" || storedBranding.status === "pending_review") {
      documentBranding.status = storedBranding.status;
    }
    if (isStringValue(storedBranding.notes)) documentBranding.notes = storedBranding.notes;
    if (Array.isArray(storedBranding.reference_evidence_names)) {
      documentBranding.reference_evidence_names = storedBranding.reference_evidence_names.filter(
        isStringValue,
      );
    }
  }
  return {
    ...EMPTY_PASSPORT_SESSION,
    ...stored,
    identity: { ...EMPTY_PASSPORT_SESSION.identity, ...stored.identity },
    decisions: { ...EMPTY_PASSPORT_SESSION.decisions, ...stored.decisions },
    evidence: Array.isArray(stored.evidence) ? stored.evidence : [],
    documentBranding,
  };
}

function StageStatus({ state }: { state: PassportStageState }) {
  const meta = STATUS_META[state];
  return (
    <span className={cn("inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[10px] font-medium", meta.className)}>
      {state === "verified" ? <Check className="size-2.5" strokeWidth={2} aria-hidden /> : null}
      {state === "blocked" || state === "needs_decision" ? <AlertTriangle className="size-2.5" strokeWidth={1.8} aria-hidden /> : null}
      {meta.label}
    </span>
  );
}

function PassportRail({
  session,
  onStage,
}: {
  session: PassportSession;
  onStage: (stage: PassportStageId) => void;
}) {
  return (
    <nav aria-label="Company Passport checkpoints" className="hidden min-h-0 w-[264px] shrink-0 overflow-y-auto border-r border-[color:var(--border)] bg-background lg:block">
      <div className="sticky top-0 p-5">
        <p className="font-mono text-[10px] uppercase tracking-[0.14em] text-[color:var(--muted-foreground)]">Company Passport</p>
        <h2 className="mt-2 truncate font-serif text-[24px] leading-tight text-foreground">
          {session.identity.companyName || "New company"}
        </h2>
        <p className="mt-2 text-[12px] leading-5 text-[color:var(--muted-foreground)]">
          One resumable record for evidence, operating decisions, authority, and verified go-live.
        </p>

        <ol className="mt-7 space-y-1">
          {PASSPORT_STAGES.map((stage, index) => {
            const state = stageState(session, stage.id);
            const active = session.currentStage === stage.id;
            return (
              <li key={stage.id}>
                <button
                  type="button"
                  onClick={() => onStage(stage.id)}
                  aria-current={active ? "step" : undefined}
                  className={cn(
                    "group flex w-full items-start gap-3 rounded-lg border px-3 py-3 text-left transition-colors duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40",
                    active
                      ? "border-[color:var(--nd-border-visible)] bg-[color:var(--apple-surface-2)]"
                      : "border-transparent hover:border-[color:var(--border)] hover:bg-[color:var(--muted)]/50",
                  )}
                >
                  <span
                    className={cn(
                      "mt-0.5 flex size-6 shrink-0 items-center justify-center rounded-md border font-mono text-[10px] tabular-nums",
                      state === "verified"
                        ? "border-[color:var(--nd-success)]/30 bg-[color:var(--nd-success)]/[0.08] text-[color:var(--nd-success)]"
                        : active
                          ? "border-primary/30 bg-primary/[0.07] text-primary"
                          : "border-[color:var(--border)] text-[color:var(--muted-foreground)]",
                    )}
                  >
                    {state === "verified" ? <Check className="size-3.5" strokeWidth={2} aria-hidden /> : index + 1}
                  </span>
                  <span className="min-w-0 flex-1">
                    <span className="block text-[13px] font-medium text-foreground">{stage.label}</span>
                    <span className="mt-1 block"><StageStatus state={state} /></span>
                  </span>
                </button>
              </li>
            );
          })}
        </ol>

        <div className="mt-7 border-t border-[color:var(--border)] pt-4">
          <p className="text-[11px] leading-4 text-[color:var(--muted-foreground)]">
            Nothing is activated until the change set is reviewed and an authorized person confirms it.
          </p>
        </div>
      </div>
    </nav>
  );
}

function MobileStageRail({ session, onStage }: { session: PassportSession; onStage: (stage: PassportStageId) => void }) {
  return (
    <nav aria-label="Company Passport checkpoints" className="overflow-x-auto border-b border-[color:var(--border)] bg-background px-4 py-2 lg:hidden">
      <ol className="flex min-w-max gap-1">
        {PASSPORT_STAGES.map((stage, index) => {
          const active = session.currentStage === stage.id;
          const state = stageState(session, stage.id);
          return (
            <li key={stage.id}>
              <button
                type="button"
                onClick={() => onStage(stage.id)}
                aria-current={active ? "step" : undefined}
                className={cn(
                  "flex min-h-9 items-center gap-2 rounded-md border px-3 text-[12px] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40",
                  active ? "border-primary/30 bg-primary/[0.06] text-primary" : "border-transparent text-[color:var(--muted-foreground)]",
                )}
              >
                <span className="font-mono text-[10px]">{state === "verified" ? "✓" : String(index + 1).padStart(2, "0")}</span>
                {stage.shortLabel}
              </button>
            </li>
          );
        })}
      </ol>
    </nav>
  );
}

function StageHeading({ eyebrow, title, description }: { eyebrow: string; title: string; description: string }) {
  return (
    <header className="mb-8">
      <p className="font-mono text-[10px] uppercase tracking-[0.14em] text-primary">{eyebrow}</p>
      <h2 className="mt-2 max-w-2xl font-serif text-[34px] leading-[1.06] tracking-[-0.02em] text-foreground sm:text-[40px]">{title}</h2>
      <p className="mt-3 max-w-2xl text-[14px] leading-6 text-[color:var(--muted-foreground)]">{description}</p>
    </header>
  );
}

function Field({ label, hint, children }: { label: string; hint?: string; children: React.ReactNode }) {
  return (
    <label className="block">
      <span className="text-[12px] font-medium text-foreground">{label}</span>
      {hint ? <span className="ml-2 text-[11px] text-[color:var(--muted-foreground)]">{hint}</span> : null}
      <span className="mt-1.5 block">{children}</span>
    </label>
  );
}

const DOCUMENT_BRANDING_OPTIONS: Array<{
  id: DocumentBrandingMode;
  title: string;
  description: string;
}> = [
  {
    id: "baseline_adapted",
    title: "Use the adapted baseline",
    description: "Start with the Gestion Velora invoice structure, adapted to this company’s identity.",
  },
  {
    id: "reference_invoice",
    title: "Share an existing invoice",
    description: "Upload an invoice or template for review before changing the company format.",
  },
  {
    id: "describe_preferred_format",
    title: "Describe a preferred format",
    description: "Tell us what the invoice should look like and we will keep it pending review.",
  },
];

function DocumentBrandingSection({
  request,
  onChange,
  onReferenceFiles,
}: {
  request: DocumentBrandingRequest;
  onChange: (request: DocumentBrandingRequest) => void;
  onReferenceFiles: (files: FileList | null) => Promise<void>;
}) {
  const missing = documentBrandingMissing(request);

  function chooseMode(mode: DocumentBrandingMode) {
    onChange({
      ...request,
      mode,
      status: mode === "baseline_adapted" ? "ready" : "pending_review",
      reference_evidence_names: mode === "reference_invoice" ? request.reference_evidence_names : [],
      notes: mode === "describe_preferred_format" ? request.notes : "",
    });
  }

  return (
    <section
      className="mt-8 border-t border-[color:var(--border)] pt-7"
      aria-labelledby="document-branding-heading"
      data-testid="document-branding-request"
    >
      <div className="flex items-start justify-between gap-4">
        <div>
          <h3 id="document-branding-heading" className="text-balance text-[14px] font-semibold text-foreground">Invoice format &amp; branding</h3>
          <p className="mt-1 max-w-2xl text-pretty text-[12px] leading-5 text-[color:var(--muted-foreground)]">
            Every new company starts from the Gestion Velora invoice structure. Company OS adapts the identity you provide, then keeps any custom request in review until an authorized profile override is approved.
          </p>
        </div>
        <span className="shrink-0 rounded-full border border-primary/25 bg-primary/[0.05] px-2 py-1 font-mono text-[9px] uppercase tracking-[0.08em] text-primary">Required choice</span>
      </div>

      <fieldset className="mt-5">
        <legend className="text-[12px] font-medium text-foreground">How should we start the invoice format?</legend>
        <div className="mt-3 grid gap-3 md:grid-cols-3">
          {DOCUMENT_BRANDING_OPTIONS.map((option) => {
            const selected = request.mode === option.id;
            return (
              <button
                key={option.id}
                type="button"
                onClick={() => chooseMode(option.id)}
                aria-pressed={selected}
                className={cn(
                  "min-h-[132px] rounded-lg border p-4 text-left transition-[border-color,background-color] duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40",
                  selected
                    ? "border-primary/35 bg-primary/[0.05]"
                    : "border-[color:var(--border)] bg-card hover:border-[color:var(--nd-border-visible)]",
                )}
              >
                <span className="flex items-center justify-between gap-3">
                  <span className={cn("flex size-7 items-center justify-center rounded-md border font-mono text-[10px]", selected ? "border-primary/25 text-primary" : "border-[color:var(--border)] text-[color:var(--muted-foreground)]")}>
                    {selected ? <Check className="size-3.5" strokeWidth={2} aria-hidden /> : "·"}
                  </span>
                  {option.id === "baseline_adapted" ? <span className="rounded-full border border-[color:var(--nd-success)]/25 px-2 py-0.5 text-[9px] font-medium text-[color:var(--nd-success)]">Recommended</span> : null}
                </span>
                <span className="mt-4 block text-[12px] font-semibold text-foreground">{option.title}</span>
                <span className="mt-1 block text-pretty text-[10.5px] leading-4 text-[color:var(--muted-foreground)]">{option.description}</span>
              </button>
            );
          })}
        </div>
      </fieldset>

      {request.mode === "baseline_adapted" ? (
        <div className="mt-4 flex items-start gap-2.5 rounded-md border border-[color:var(--nd-success)]/25 bg-[color:var(--nd-success)]/[0.05] p-3" role="status">
          <ShieldCheck className="mt-0.5 size-3.5 shrink-0 text-[color:var(--nd-success)]" strokeWidth={1.7} aria-hidden />
          <p className="text-pretty text-[10.5px] leading-4 text-[color:var(--muted-foreground)]">
            Ready to use. The final invoice will use the company name and any optional invoice identity below; missing tax, payment, and contact details stay visible for review.
          </p>
        </div>
      ) : null}

      {request.mode === "reference_invoice" ? (
        <div className="mt-4 rounded-md border border-[color:var(--nd-warning)]/30 bg-[color:var(--nd-warning)]/[0.06] p-4">
          <div className="flex items-start gap-3">
            <FileText className="mt-0.5 size-4 shrink-0 text-[color:var(--nd-warning)]" strokeWidth={1.6} aria-hidden />
            <div className="min-w-0 flex-1">
              <p className="text-[11.5px] font-medium text-foreground">Upload the invoice or template you want reviewed</p>
              <p className="mt-1 text-pretty text-[10.5px] leading-4 text-[color:var(--muted-foreground)]">It will be added to the existing Passport evidence chain. It is reference evidence only; it will not silently replace the approved company format.</p>
              <label className="mt-3 inline-flex min-h-9 cursor-pointer items-center gap-2 rounded-md border border-[color:var(--nd-warning)]/35 bg-background px-3 text-[11px] font-medium text-foreground hover:bg-[color:var(--muted)]/55 focus-within:ring-2 focus-within:ring-primary/30">
                <Upload className="size-3.5" strokeWidth={1.6} aria-hidden />
                Choose invoice or template
                <input
                  type="file"
                  multiple
                  accept=".pdf,.docx,.xlsx,.csv,.txt"
                  className="sr-only"
                  onChange={(event) => {
                    void onReferenceFiles(event.target.files);
                    event.currentTarget.value = "";
                  }}
                />
              </label>
              {request.reference_evidence_names.length ? (
                <ul className="mt-3 space-y-1" aria-label="Invoice references staged for review">
                  {request.reference_evidence_names.map((name) => (
                    <li key={name} className="truncate font-mono text-[9.5px] text-[color:var(--muted-foreground)]">{name}</li>
                  ))}
                </ul>
              ) : null}
            </div>
          </div>
        </div>
      ) : null}

      {request.mode === "describe_preferred_format" ? (
        <label className="mt-4 block">
          <span className="text-[11.5px] font-medium text-foreground">Describe the preferred invoice format</span>
          <span className="mt-1 block text-[10.5px] text-[color:var(--muted-foreground)]">Mention language, page layout, tax display, payment terms, sections, branding, or anything that must remain unchanged.</span>
          <Textarea
            value={request.notes}
            onChange={(event) => onChange({ ...request, notes: event.target.value, status: "pending_review" })}
            placeholder="Example: Keep the bilingual layout, use our dark green accent, show a separate reimbursement section, and use Net 30 terms."
            className="mt-3 min-h-[124px] resize-y bg-[color:var(--muted)]/55 text-[12px] leading-5"
          />
        </label>
      ) : null}

      {missing.length ? (
        <p className="mt-3 text-[10.5px] leading-4 text-[color:var(--nd-warning)]" role="status">
          Complete this choice before continuing: {missing.join(", ")}.
        </p>
      ) : null}
    </section>
  );
}

function ExistingBusinessOnboarding({
  session,
  companies,
  onSelection,
  onIdentity,
  onVerifyCompany,
  durableReady,
  importBusy,
  onApproveImport,
  onRollbackImport,
}: {
  session: PassportSession;
  companies: HsmCompanyRow[];
  onSelection: (selection: ExistingBusinessSelection) => void;
  onIdentity: (identity: PassportIdentity) => void;
  onVerifyCompany: (companyId: string) => Promise<void>;
  durableReady: boolean;
  importBusy: "approve" | "rollback" | null;
  onApproveImport: (files: File[], review: ExistingBusinessImportReview) => Promise<void>;
  onRollbackImport: () => Promise<void>;
}) {
  const selection = session.existingBusiness;
  const [selectedCompanyId, setSelectedCompanyId] = useState(selection?.linkedCompanyId ?? "");
  const [localFiles, setLocalFiles] = useState<File[]>([]);
  const [extractionPreview, setExtractionPreview] = useState<ExistingBusinessExtractionPreview[]>([]);
  const [reviewError, setReviewError] = useState("");
  const [linking, setLinking] = useState(false);
  const [linkError, setLinkError] = useState("");
  const review = selection?.review;
  const importApproved = selection?.importReceipt?.status === "approved";

  function rebuildReview({
    selectedSourceIndexes = review?.files.filter((file) => file.selected).map((file) => file.sourceIndex) ?? [],
    duplicateDisposition = review?.duplicateDisposition ?? "unresolved",
    commissioningApproved = review?.commissioningApproved ?? false,
  }: {
    selectedSourceIndexes?: number[];
    duplicateDisposition?: ExistingBusinessImportReview["duplicateDisposition"];
    commissioningApproved?: boolean;
  } = {}) {
    if (!selection || !localFiles.length || importApproved) return;
    const nextReview = buildExistingBusinessImportReview({
      files: localFiles,
      companies,
      selectedSourceIndexes,
      duplicateDisposition,
      commissioningApproved,
    });
    onSelection({ ...selection, choice: "create_new", review: nextReview, bindingVerified: false });
    setExtractionPreview([]);
    setReviewError("");
  }

  function choose(choice: ExistingBusinessChoice) {
    if (!selection) return;
    const plan = planExistingBusinessOnboarding({ choice, preview: selection.preview, companyId: selectedCompanyId });
    onSelection({
      ...selection,
      choice,
      linkedCompanyId: plan.companyId,
      bindingVerified: false,
    });
    setLinkError("");
  }

  async function verifyExistingCompany() {
    if (!selection) return;
    const plan = planExistingBusinessOnboarding({
      choice: "link_existing",
      preview: selection.preview,
      companyId: selectedCompanyId,
    });
    if (!plan.ok || !plan.companyId) {
      setLinkError("Choose a company already authorized on this computer.");
      return;
    }
    setLinking(true);
    setLinkError("");
    try {
      await onVerifyCompany(plan.companyId);
      onSelection({
        ...selection,
        choice: "link_existing",
        linkedCompanyId: plan.companyId,
        bindingVerified: true,
      });
    } catch (cause) {
      setLinkError(customerSafeError(cause));
    } finally {
      setLinking(false);
    }
  }

  return (
    <section
      className="mt-8 border-y border-[color:var(--border)] py-7"
      aria-labelledby="existing-business-heading"
      data-testid="existing-business-onboarding"
    >
      <div className="grid gap-7 lg:grid-cols-[minmax(0,0.85fr)_minmax(320px,1.15fr)]">
        <div>
          <p className="font-mono text-[9px] uppercase tracking-[0.14em] text-primary">Local discovery</p>
          <h3 id="existing-business-heading" className="mt-2 font-serif text-[22px] leading-tight text-foreground">
            Bring the business you already have.
          </h3>
          <p className="mt-3 max-w-md text-[12px] leading-5 text-[color:var(--muted-foreground)]">
            Select one folder. Company OS inspects bounded names and sizes in this browser to prepare a Passport preview.
          </p>
          <label className="mt-5 inline-flex min-h-10 cursor-pointer items-center gap-2 rounded-md border border-primary/30 bg-primary/[0.06] px-3.5 text-[12px] font-medium text-primary transition-colors hover:bg-primary/[0.1] focus-within:ring-2 focus-within:ring-primary/30">
            <FolderOpen className="size-4" strokeWidth={1.6} aria-hidden />
            {selection ? "Choose another folder" : "Choose business folder"}
            <input
              className="sr-only"
              type="file"
              multiple
              disabled={importApproved}
              {...{ webkitdirectory: "", directory: "" }}
              onChange={(event) => {
                const files = Array.from(event.target.files ?? []);
                setLocalFiles(files);
                setExtractionPreview([]);
                const preview = summarizeExistingBusinessFolder(files);
                const choice = selection?.choice ?? "create_new";
                const plan = planExistingBusinessOnboarding({ choice, preview, companyId: selectedCompanyId });
                const nextReview = buildExistingBusinessImportReview({ files, companies });
                onSelection({ choice, preview, linkedCompanyId: plan.companyId, bindingVerified: false, review: nextReview });
              }}
            />
          </label>
          <div className="mt-5 flex items-start gap-2.5 border-l border-[color:var(--nd-warning)]/50 pl-3">
            <ShieldCheck className="mt-0.5 size-3.5 shrink-0 text-[color:var(--nd-warning)]" strokeWidth={1.6} aria-hidden />
            <p className="text-[10.5px] leading-4 text-[color:var(--muted-foreground)]">
              <strong className="font-medium text-foreground">Folder evidence is not company authority.</strong> No files have been uploaded, and a folder name can never grant tenant access.
            </p>
          </div>
        </div>

        <div className="min-w-0">
          {selection ? (
            <>
              <div className="flex items-start justify-between gap-4 border-b border-[color:var(--border)] pb-4">
                <div className="min-w-0">
                  <p className="truncate text-[14px] font-semibold text-foreground">{selection.preview.rootName}</p>
                  <p className="mt-1 text-[10.5px] text-[color:var(--muted-foreground)]">
                    {selection.preview.fileCount.toLocaleString()} files · {humanFileSize(selection.preview.totalBytes)} reviewed locally
                  </p>
                </div>
                <span className="shrink-0 rounded-full border border-[color:var(--border)] px-2 py-1 font-mono text-[8.5px] uppercase tracking-[0.08em] text-[color:var(--muted-foreground)]">Preview only</span>
              </div>

              {selection.preview.signals.length ? (
                <div className="mt-3 flex flex-wrap gap-1.5" aria-label="Detected business evidence">
                  {selection.preview.signals.map((signal) => (
                    <span key={signal} className="rounded border border-[color:var(--border)] px-2 py-1 font-mono text-[8.5px] uppercase tracking-[0.06em] text-[color:var(--muted-foreground)]">
                      {signal.replaceAll("_", " ")}
                    </span>
                  ))}
                </div>
              ) : null}

              <fieldset className="mt-5">
                <legend className="text-[11px] font-medium text-foreground">What should Company OS do with it?</legend>
                <div className="mt-2 divide-y divide-[color:var(--border)] border-y border-[color:var(--border)]">
                  {([
                    ["link_existing", "Link an existing company", "Verify a company already authorized on this computer."],
                    ["create_new", "Create a new company", "Prefill a new Passport; review evidence before commissioning."],
                    ["context_only", "Use as local context only", "Keep the selection local without creating, linking, or importing a tenant."],
                  ] as const).map(([choice, label, description]) => (
                    <button
                      key={choice}
                      type="button"
                      onClick={() => choose(choice)}
                      aria-pressed={selection.choice === choice}
                      className={cn(
                        "flex w-full items-start gap-3 px-1 py-3 text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-primary/30",
                        selection.choice === choice ? "text-foreground" : "text-[color:var(--muted-foreground)] hover:text-foreground",
                      )}
                    >
                      <span className={cn("mt-0.5 flex size-4 shrink-0 items-center justify-center rounded-full border", selection.choice === choice ? "border-primary bg-primary text-primary-foreground" : "border-[color:var(--nd-border-visible)]")}>
                        {selection.choice === choice ? <Check className="size-2.5" strokeWidth={2.2} aria-hidden /> : null}
                      </span>
                      <span>
                        <span className="block text-[11.5px] font-medium">{label}</span>
                        <span className="mt-0.5 block text-[10px] leading-4 text-[color:var(--muted-foreground)]">{description}</span>
                      </span>
                    </button>
                  ))}
                </div>
              </fieldset>

              {selection.choice === "link_existing" ? (
                <div className="mt-4 flex flex-col gap-2 sm:flex-row">
                  <label className="sr-only" htmlFor="existing-business-company">Existing company</label>
                  <select
                    id="existing-business-company"
                    value={selectedCompanyId}
                    onChange={(event) => {
                      setSelectedCompanyId(event.target.value);
                      onSelection({ ...selection, linkedCompanyId: event.target.value, bindingVerified: false });
                    }}
                    className="h-10 min-w-0 flex-1 rounded-md border border-[color:var(--border)] bg-[color:var(--muted)]/55 px-3 text-[11.5px] text-foreground outline-none focus-visible:ring-2 focus-visible:ring-primary/30"
                  >
                    <option value="">Choose an authorized company</option>
                    {companies.map((company) => <option key={company.id} value={company.id}>{company.display_name}</option>)}
                  </select>
                  <Button type="button" variant="outline" onClick={() => void verifyExistingCompany()} disabled={linking || !selectedCompanyId}>
                    {linking ? <Loader2 className="size-3.5 animate-spin" aria-hidden /> : <ShieldCheck className="size-3.5" aria-hidden />}
                    Verify and link
                  </Button>
                </div>
              ) : null}

              {selection.bindingVerified ? (
                <p className="mt-3 flex items-center gap-2 text-[10.5px] text-[color:var(--nd-success)]" role="status">
                  <CheckCircle2 className="size-3.5" aria-hidden /> Company binding verified on this computer.
                </p>
              ) : null}
              {selection.choice === "context_only" ? (
                <p className="mt-3 text-[10.5px] leading-4 text-[color:var(--muted-foreground)]" role="status">
                  Metadata preview is ready. This does not attach the folder or its files to model context, and no tenant action will be taken.
                </p>
              ) : null}
              {linkError ? <p className="mt-3 text-[10.5px] text-destructive" role="alert">{linkError}</p> : null}

              {selection.choice === "create_new" && review ? (
                <div className="mt-7 space-y-6 border-t border-[color:var(--border)] pt-6">
                  <section aria-labelledby="suggested-company-identity-heading">
                    <div className="flex flex-wrap items-start justify-between gap-3">
                      <div>
                        <h4 id="suggested-company-identity-heading" className="text-[12px] font-semibold text-foreground">Suggested company identity</h4>
                        <p className="mt-1 text-[10.5px] text-[color:var(--muted-foreground)]">Recommendation from folder metadata. It is not company authority.</p>
                      </div>
                      <Button
                        type="button"
                        size="sm"
                        variant="outline"
                        disabled={importApproved}
                        onClick={() => onIdentity({
                          ...session.identity,
                          companyName: review.identity.companyName,
                          industry: review.identity.industry ?? session.identity.industry,
                        })}
                      >
                        Apply suggestion
                      </Button>
                    </div>
                    <dl className="mt-3 grid gap-2 rounded-md border border-[color:var(--border)] bg-[color:var(--muted)]/30 p-3 sm:grid-cols-2">
                      <div><dt className="font-mono text-[8.5px] uppercase text-[color:var(--muted-foreground)]">Name</dt><dd className="mt-1 text-[11.5px] text-foreground">{review.identity.companyName}</dd></div>
                      <div><dt className="font-mono text-[8.5px] uppercase text-[color:var(--muted-foreground)]">Industry</dt><dd className="mt-1 text-[11.5px] text-foreground">{review.identity.industry ?? "No confident suggestion"}</dd></div>
                    </dl>
                  </section>

                  <section aria-labelledby="duplicate-company-heading">
                    <h4 id="duplicate-company-heading" className="text-[12px] font-semibold text-foreground">Duplicate-company detection</h4>
                    {review.duplicates.length ? (
                      <div className="mt-2 rounded-md border border-[color:var(--nd-warning)]/35 bg-[color:var(--nd-warning)]/[0.05] p-3">
                        <p className="text-[11px] font-medium text-foreground">Possible existing company</p>
                        {review.duplicates.map((duplicate) => (
                          <div key={duplicate.companyId} className="mt-2 flex flex-wrap items-center justify-between gap-2">
                            <span className="text-[10.5px] text-[color:var(--muted-foreground)]">{duplicate.displayName}</span>
                            <Button
                              type="button"
                              size="sm"
                              variant="outline"
                              disabled={importApproved}
                              onClick={() => {
                                setSelectedCompanyId(duplicate.companyId);
                                onSelection({ ...selection, choice: "link_existing", linkedCompanyId: duplicate.companyId, bindingVerified: false });
                              }}
                            >Use existing company</Button>
                          </div>
                        ))}
                        <label className="mt-3 flex items-start gap-2 text-[10.5px] text-foreground">
                          <input
                            type="checkbox"
                            className="mt-0.5"
                            checked={review.duplicateDisposition === "separate_company"}
                            disabled={importApproved || !localFiles.length}
                            onChange={(event) => rebuildReview({ duplicateDisposition: event.target.checked ? "separate_company" : "unresolved" })}
                          />
                          I confirm this is a separate company.
                        </label>
                      </div>
                    ) : (
                      <p className="mt-2 text-[10.5px] text-[color:var(--muted-foreground)]">No normalized-name match was found among companies already authorized on this computer.</p>
                    )}
                  </section>

                  <section aria-labelledby="document-categories-heading">
                    <h4 id="document-categories-heading" className="text-[12px] font-semibold text-foreground">Document categories</h4>
                    <div className="mt-2 grid gap-2 sm:grid-cols-2">
                      {review.categories.map((category) => (
                        <div key={category.id} className="rounded border border-[color:var(--border)] px-3 py-2">
                          <p className="text-[10.5px] font-medium text-foreground">{category.label}</p>
                          <p className="mt-0.5 font-mono text-[8.5px] text-[color:var(--muted-foreground)]">{category.fileCount} files · {humanFileSize(category.totalBytes)}</p>
                        </div>
                      ))}
                    </div>
                  </section>

                  <section aria-labelledby="secret-personal-review-heading">
                    <h4 id="secret-personal-review-heading" className="text-[12px] font-semibold text-foreground">Secret & personal-data review</h4>
                    <div className="mt-2 grid grid-cols-3 gap-2 text-center">
                      {[
                        ["Secrets blocked", review.risks.secretFileCount],
                        ["Personal data", review.risks.personalDataFileCount],
                        ["Financial", review.risks.financialFileCount],
                      ].map(([label, count]) => (
                        <div key={String(label)} className="rounded border border-[color:var(--border)] p-2"><strong className="block font-mono text-[13px] text-foreground">{count}</strong><span className="text-[8.5px] text-[color:var(--muted-foreground)]">{label}</span></div>
                      ))}
                    </div>
                    <p className="mt-2 text-[9.5px] leading-4 text-[color:var(--muted-foreground)]">Secret-shaped paths are hidden and cannot be selected. Personal and financial files require individual selection.</p>
                  </section>

                  <section aria-labelledby="selective-ingestion-heading">
                    <div className="flex flex-wrap items-center justify-between gap-3">
                      <div>
                        <h4 id="selective-ingestion-heading" className="text-[12px] font-semibold text-foreground">Selective ingestion</h4>
                        <p className="mt-1 text-[10px] text-[color:var(--muted-foreground)]">Nothing is selected by default.</p>
                      </div>
                      <Button
                        type="button"
                        size="sm"
                        variant="outline"
                        disabled={importApproved || !localFiles.length || !review.files.some((file) => file.selected)}
                        onClick={() => {
                          void previewExistingBusinessExtraction({ files: localFiles, review })
                            .then(setExtractionPreview)
                            .catch((cause) => setReviewError(customerSafeError(cause)));
                        }}
                      >Preview selected extraction</Button>
                    </div>
                    {!localFiles.length && !importApproved ? <p className="mt-2 text-[10px] text-[color:var(--nd-warning)]">Choose the folder again to change selection or generate extraction previews; browser file access is never persisted.</p> : null}
                    <div className="mt-3 max-h-64 divide-y divide-[color:var(--border)] overflow-y-auto border-y border-[color:var(--border)]">
                      {review.files.map((file) => (
                        <label key={`${file.sourceIndex}-${file.displayPath}`} className={cn("flex items-start gap-2 py-2 text-[10px]", file.selectable ? "text-foreground" : "text-[color:var(--muted-foreground)]")}>
                          <input
                            type="checkbox"
                            className="mt-0.5"
                            checked={file.selected}
                            disabled={importApproved || !localFiles.length || !file.selectable}
                            onChange={(event) => {
                              const selected = new Set(review.files.filter((item) => item.selected).map((item) => item.sourceIndex));
                              if (event.target.checked) selected.add(file.sourceIndex); else selected.delete(file.sourceIndex);
                              rebuildReview({ selectedSourceIndexes: [...selected] });
                            }}
                          />
                          <span className="min-w-0 flex-1"><span className="block truncate">{file.displayPath}</span><span className="mt-0.5 block font-mono text-[8px] uppercase text-[color:var(--muted-foreground)]">{file.category.replaceAll("_", " ")} · {file.risk ?? file.extraction.replaceAll("_", " ")}</span></span>
                        </label>
                      ))}
                    </div>
                    {extractionPreview.length ? (
                      <div className="mt-3 space-y-2" aria-label="Extraction preview">
                        <p className="text-[10.5px] font-medium text-foreground">Extraction preview</p>
                        {extractionPreview.map((item) => (
                          <div key={item.sourceIndex} className="rounded border border-[color:var(--border)] p-3">
                            <p className="truncate font-mono text-[8.5px] text-[color:var(--muted-foreground)]">{item.displayPath} · {item.status.replaceAll("_", " ")}</p>
                            {item.snippet ? <pre className="mt-2 max-h-28 overflow-auto whitespace-pre-wrap text-[9.5px] leading-4 text-foreground">{item.snippet}</pre> : null}
                          </div>
                        ))}
                      </div>
                    ) : null}
                  </section>

                  <section aria-labelledby="proposed-workflows-policies-heading">
                    <h4 id="proposed-workflows-policies-heading" className="text-[12px] font-semibold text-foreground">Proposed workflows & policies</h4>
                    <p className="mt-1 text-[10px] text-[color:var(--muted-foreground)]">These are recommendations for the later operating draft, not active rules.</p>
                    <ul className="mt-2 space-y-2">
                      {[...review.proposedWorkflows, ...review.proposedPolicies].map((proposal) => (
                        <li key={proposal.id} className="border-l border-primary/30 pl-3 text-[10px] leading-4"><strong className="font-medium text-foreground">{proposal.title}</strong><span className="block text-[color:var(--muted-foreground)]">{proposal.rationale}</span></li>
                      ))}
                    </ul>
                  </section>

                  <section aria-labelledby="explicit-commissioning-heading" className="rounded-md border border-primary/25 bg-primary/[0.035] p-4">
                    <h4 id="explicit-commissioning-heading" className="text-[12px] font-semibold text-foreground">Explicit commissioning approval</h4>
                    <label className="mt-3 flex items-start gap-2 text-[10.5px] leading-4 text-foreground">
                      <input
                        type="checkbox"
                        className="mt-0.5"
                        checked={review.commissioningApproved}
                        disabled={importApproved || !localFiles.length}
                        onChange={(event) => rebuildReview({ commissioningApproved: event.target.checked })}
                      />
                      I approve importing only the checked evidence and carrying these recommendations into the Passport review. I understand this does not silently activate workflows or policies.
                    </label>
                    {!durableReady ? <p className="mt-2 text-[9.5px] text-[color:var(--nd-warning)]">A durable Company Passport connection is required to issue an import receipt.</p> : null}
                    {review.approvalBlockers.length ? <p className="mt-2 text-[9.5px] text-[color:var(--muted-foreground)]">Still needed: {review.approvalBlockers.map((item) => item.replaceAll("_", " ")).join(", ")}.</p> : null}
                    <Button
                      type="button"
                      className="mt-3"
                      disabled={importApproved || importBusy !== null || !durableReady || !localFiles.length || review.approvalBlockers.length > 0}
                      onClick={() => {
                        setReviewError("");
                        void onApproveImport(localFiles, review).catch((cause) => setReviewError(customerSafeError(cause)));
                      }}
                    >
                      {importBusy === "approve" ? <Loader2 className="size-3.5 animate-spin" aria-hidden /> : <ShieldCheck className="size-3.5" aria-hidden />}
                      Approve selective ingestion
                    </Button>
                    {reviewError ? <p className="mt-2 text-[10px] text-destructive" role="alert">{reviewError}</p> : null}
                  </section>

                  {selection.importReceipt ? (
                    <section aria-labelledby="import-receipt-heading" className="rounded-md border border-[color:var(--nd-success)]/30 bg-[color:var(--nd-success)]/[0.035] p-4">
                      <h4 id="import-receipt-heading" className="text-[12px] font-semibold text-foreground">Import receipt &amp; rollback plan</h4>
                      <p className="mt-2 text-[10px] text-[color:var(--muted-foreground)]">Status: <strong className="text-foreground">{selection.importReceipt.status.replaceAll("_", " ")}</strong></p>
                      <p className="mt-1 break-all font-mono text-[8px] text-[color:var(--muted-foreground)]">Receipt {selection.importReceipt.receiptHash}</p>
                      {selection.importReceipt.rollbackReceiptHash ? <p className="mt-1 break-all font-mono text-[8px] text-[color:var(--muted-foreground)]">Rollback {selection.importReceipt.rollbackReceiptHash}</p> : null}
                      <p className="mt-2 text-[9.5px] leading-4 text-[color:var(--muted-foreground)]">{review.rollback.effect}</p>
                      {selection.importReceipt.rollbackAvailable ? (
                        <Button type="button" size="sm" variant="outline" className="mt-3" disabled={importBusy !== null} onClick={() => void onRollbackImport().catch((cause) => setReviewError(customerSafeError(cause)))}>
                          {importBusy === "rollback" ? <Loader2 className="size-3.5 animate-spin" aria-hidden /> : <RefreshCw className="size-3.5" aria-hidden />}
                          Rollback imported evidence
                        </Button>
                      ) : null}
                    </section>
                  ) : null}
                </div>
              ) : null}
            </>
          ) : (
            <div className="flex min-h-[250px] items-center border-y border-dashed border-[color:var(--nd-border-visible)]">
              <div className="py-8">
                <FileText className="size-5 text-[color:var(--muted-foreground)]" strokeWidth={1.4} aria-hidden />
                <p className="mt-4 text-[12px] font-medium text-foreground">No folder selected</p>
                <p className="mt-1 max-w-sm text-[10.5px] leading-4 text-[color:var(--muted-foreground)]">Company OS will show a bounded metadata preview before asking whether to link, create, or keep it local.</p>
              </div>
            </div>
          )}
        </div>
      </div>
    </section>
  );
}

function IdentityStage({
  session,
  companies,
  onMode,
  onIdentity,
  onDocumentBranding,
  onReferenceFiles,
  onExistingBusiness,
  onVerifyCompany,
  durableReady,
  importBusy,
  onApproveImport,
  onRollbackImport,
}: {
  session: PassportSession;
  companies: HsmCompanyRow[];
  onMode: (mode: PassportMode) => void;
  onIdentity: (identity: PassportIdentity) => void;
  onDocumentBranding: (request: DocumentBrandingRequest) => void;
  onReferenceFiles: (files: FileList | null) => Promise<void>;
  onExistingBusiness: (selection: ExistingBusinessSelection) => void;
  onVerifyCompany: (companyId: string) => Promise<void>;
  durableReady: boolean;
  importBusy: "approve" | "rollback" | null;
  onApproveImport: (files: File[], review: ExistingBusinessImportReview) => Promise<void>;
  onRollbackImport: () => Promise<void>;
}) {
  const identity = session.identity;
  return (
    <>
      <StageHeading
        eyebrow="01 · Identity"
        title="Start with the company, not the technology."
        description="Tell us who this workspace belongs to and how you want to complete the setup. Technical configuration stays behind the Passport."
      />

      <section aria-labelledby="setup-path-heading">
        <h3 id="setup-path-heading" className="text-[12px] font-semibold text-foreground">How are you setting up this company?</h3>
        <div className="mt-3 grid gap-3 md:grid-cols-3">
          {MODE_OPTIONS.map((option) => {
            const Icon = option.icon;
            const selected = session.mode === option.id;
            return (
              <button
                key={option.id}
                type="button"
                onClick={() => onMode(option.id)}
                aria-pressed={selected}
                className={cn(
                  "min-h-[132px] rounded-lg border p-4 text-left transition-[border-color,background-color] duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40",
                  selected
                    ? "border-primary/35 bg-primary/[0.05]"
                    : "border-[color:var(--border)] bg-card hover:border-[color:var(--nd-border-visible)]",
                )}
              >
                <span className="flex items-center justify-between">
                  <span className={cn("flex size-8 items-center justify-center rounded-md border", selected ? "border-primary/25 text-primary" : "border-[color:var(--border)] text-[color:var(--muted-foreground)]")}>
                    <Icon className="size-4" strokeWidth={1.6} aria-hidden />
                  </span>
                  {selected ? <CheckCircle2 className="size-4 text-primary" strokeWidth={1.8} aria-hidden /> : null}
                </span>
                <span className="mt-4 block text-[13px] font-semibold text-foreground">{option.title}</span>
                <span className="mt-1 block text-[11.5px] leading-4 text-[color:var(--muted-foreground)]">{option.description}</span>
              </button>
            );
          })}
        </div>
      </section>

      {session.mode === "import" ? (
        <ExistingBusinessOnboarding
          session={session}
          companies={companies}
          onSelection={onExistingBusiness}
          onIdentity={onIdentity}
          onVerifyCompany={onVerifyCompany}
          durableReady={durableReady}
          importBusy={importBusy}
          onApproveImport={onApproveImport}
          onRollbackImport={onRollbackImport}
        />
      ) : null}

      <section className="mt-8 border-t border-[color:var(--border)] pt-7" aria-labelledby="company-identity-heading">
        <div className="flex items-start justify-between gap-4">
          <div>
            <h3 id="company-identity-heading" className="text-[14px] font-semibold text-foreground">Company identity</h3>
            <p className="mt-1 text-[12px] text-[color:var(--muted-foreground)]">We use this to scope evidence, authority, and the workspace.</p>
          </div>
          <span className="rounded-full border border-[color:var(--border)] px-2 py-1 font-mono text-[9px] uppercase tracking-[0.08em] text-[color:var(--muted-foreground)]">Required</span>
        </div>
        <div className="mt-5 grid gap-5 sm:grid-cols-2">
          <Field label="Company name">
            <Input
              autoComplete="organization"
              value={identity.companyName}
              onChange={(event) => onIdentity({ ...identity, companyName: event.target.value })}
              placeholder="Gestion Velora Inc."
              className="bg-[color:var(--muted)]/55"
            />
          </Field>
          <Field label="Primary location">
            <Input
              autoComplete="address-level2"
              value={identity.primaryLocation}
              onChange={(event) => onIdentity({ ...identity, primaryLocation: event.target.value })}
              placeholder="Montréal, Québec"
              className="bg-[color:var(--muted)]/55"
            />
          </Field>
        </div>

        <div className="mt-5 grid gap-5 sm:grid-cols-2">
          <Field label="Legal business name" hint="Optional; used for payment text when provided">
            <Input
              autoComplete="organization"
              value={identity.legalName ?? ""}
              onChange={(event) => onIdentity({ ...identity, legalName: event.target.value })}
              placeholder="Legal name on the invoice"
              className="bg-[color:var(--muted)]/55"
            />
          </Field>
          <Field label="Invoice / brand name" hint="Optional; defaults to company name">
            <Input
              autoComplete="organization"
              value={identity.invoiceDisplayName ?? ""}
              onChange={(event) => onIdentity({ ...identity, invoiceDisplayName: event.target.value })}
              placeholder="Name customers should see"
              className="bg-[color:var(--muted)]/55"
            />
          </Field>
          <Field label="Billing email" hint="Optional; separate from setup authority">
            <Input
              type="email"
              autoComplete="email"
              value={identity.billingEmail ?? ""}
              onChange={(event) => onIdentity({ ...identity, billingEmail: event.target.value })}
              placeholder="billing@company.com"
              className="bg-[color:var(--muted)]/55"
            />
          </Field>
          <Field label="Website" hint="Optional; shown only when supplied">
            <Input
              type="url"
              autoComplete="url"
              value={identity.website ?? ""}
              onChange={(event) => onIdentity({ ...identity, website: event.target.value })}
              placeholder="https://company.com"
              className="bg-[color:var(--muted)]/55"
            />
          </Field>
        </div>

        <fieldset className="mt-5">
          <legend className="text-[12px] font-medium text-foreground">What kind of work does the company manage?</legend>
          <div className="mt-2 flex flex-wrap gap-2">
            {INDUSTRIES.map((industry) => (
              <button
                key={industry}
                type="button"
                onClick={() => onIdentity({ ...identity, industry })}
                aria-pressed={identity.industry === industry}
                className={cn(
                  "min-h-9 rounded-md border px-3 text-[12px] transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40",
                  identity.industry === industry
                    ? "border-primary/30 bg-primary/[0.06] text-primary"
                    : "border-[color:var(--border)] bg-card text-[color:var(--muted-foreground)] hover:text-foreground",
                )}
              >
                {industry}
              </button>
            ))}
          </div>
        </fieldset>

        <div className="mt-5 grid gap-5 sm:grid-cols-2">
          <Field label="Authorized lead">
            <Input
              autoComplete="name"
              value={identity.ownerName}
              onChange={(event) => onIdentity({ ...identity, ownerName: event.target.value })}
              placeholder="Full name"
              className="bg-[color:var(--muted)]/55"
            />
          </Field>
          <Field label="Work email" hint="Used for authority handoff">
            <Input
              type="email"
              autoComplete="email"
              value={identity.ownerEmail}
              onChange={(event) => onIdentity({ ...identity, ownerEmail: event.target.value })}
              placeholder="owner@company.com"
              className="bg-[color:var(--muted)]/55"
            />
          </Field>
        </div>

        <fieldset className="mt-5">
          <legend className="text-[12px] font-medium text-foreground">Preferred working language</legend>
          <div className="mt-2 inline-flex rounded-md border border-[color:var(--border)] bg-[color:var(--muted)]/55 p-1">
            {(["en-CA", "fr-CA"] as const).map((locale) => (
              <button
                key={locale}
                type="button"
                onClick={() => onIdentity({ ...identity, preferredLocale: locale })}
                aria-pressed={identity.preferredLocale === locale}
                className={cn(
                  "flex min-h-8 items-center gap-2 rounded px-3 text-[11.5px] transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40",
                  identity.preferredLocale === locale ? "bg-card font-medium text-foreground" : "text-[color:var(--muted-foreground)]",
                )}
              >
                <Languages className="size-3.5" strokeWidth={1.5} aria-hidden />
                {locale === "en-CA" ? "English (Canada)" : "Français (Canada)"}
              </button>
            ))}
          </div>
        </fieldset>
      </section>

      <DocumentBrandingSection
        request={session.documentBranding}
        onChange={onDocumentBranding}
        onReferenceFiles={onReferenceFiles}
      />
    </>
  );
}

function EvidenceStage({
  session,
  onNotes,
  onFiles,
  onRemove,
  busy,
  onGenerate,
}: {
  session: PassportSession;
  onNotes: (notes: string) => void;
  onFiles: (files: FileList | null) => void;
  onRemove: (id: string) => void;
  busy: boolean;
  onGenerate: () => void;
}) {
  return (
    <>
      <StageHeading
        eyebrow="02 · Evidence"
        title="Show us how the company already works."
        description="Start with existing documents and operating notes. Company OS uses accepted evidence before asking another question."
      />

      <section className="rounded-lg border border-[color:var(--border)] bg-card p-5" aria-labelledby="evidence-upload-heading">
        <div className="flex items-start gap-3">
          <span className="flex size-9 shrink-0 items-center justify-center rounded-md border border-[color:var(--border)] text-primary">
            <Upload className="size-4" strokeWidth={1.6} aria-hidden />
          </span>
          <div>
            <h3 id="evidence-upload-heading" className="text-[14px] font-semibold text-foreground">Add existing company documents</h3>
            <p className="mt-1 text-[12px] leading-5 text-[color:var(--muted-foreground)]">
              Policies, contracts, procedures, organization charts, budgets, service standards, and prior reports are useful starting points.
            </p>
          </div>
        </div>
        <label
          htmlFor="passport-evidence-files"
          className="mt-5 flex min-h-[132px] cursor-pointer flex-col items-center justify-center rounded-lg border border-dashed border-[color:var(--nd-border-visible)] bg-[color:var(--muted)]/45 px-5 text-center transition-colors hover:bg-[color:var(--muted)]/70 focus-within:ring-2 focus-within:ring-ring/40"
        >
          <Upload className="size-5 text-[color:var(--muted-foreground)]" strokeWidth={1.5} aria-hidden />
          <span className="mt-3 text-[13px] font-medium text-foreground">Choose files</span>
          <span className="mt-1 text-[11px] text-[color:var(--muted-foreground)]">PDF, DOCX, XLSX, CSV or TXT · maximum 5 MB per file</span>
          <input
            id="passport-evidence-files"
            type="file"
            multiple
            accept=".pdf,.docx,.xlsx,.csv,.txt"
            className="sr-only"
            onChange={(event) => onFiles(event.target.files)}
          />
        </label>

        {session.evidence.length ? (
          <ul className="mt-4 divide-y divide-[color:var(--border)] border-y border-[color:var(--border)]" aria-label="Staged evidence">
            {session.evidence.map((item) => (
              <li key={item.id} className="flex min-h-12 items-center gap-3 py-2.5">
                <FileText className="size-4 shrink-0 text-[color:var(--muted-foreground)]" strokeWidth={1.5} aria-hidden />
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-[12px] font-medium text-foreground">{item.name}</span>
                  <span className="mt-0.5 block font-mono text-[9.5px] text-[color:var(--muted-foreground)]">
                    {humanFileSize(item.size)} · {
                      item.status === "read" || item.status === "extracted"
                        ? "text extracted and receipt recorded"
                        : item.status === "failed"
                          ? `extraction needs attention${item.failureCode ? ` · ${item.failureCode}` : ""}`
                          : "waiting for durable extraction"
                    }
                  </span>
                </span>
                <button
                  type="button"
                  onClick={() => onRemove(item.id)}
                  className="flex size-8 items-center justify-center rounded-md text-[color:var(--muted-foreground)] hover:bg-[color:var(--muted)] hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
                  aria-label={`Remove ${item.name}`}
                >
                  <X className="size-3.5" strokeWidth={1.6} aria-hidden />
                </button>
              </li>
            ))}
          </ul>
        ) : null}
      </section>

      <section className="mt-6 rounded-lg border border-[color:var(--border)] bg-card p-5" aria-labelledby="operating-notes-heading">
        <h3 id="operating-notes-heading" className="text-[14px] font-semibold text-foreground">Add what the documents may not explain</h3>
        <p className="mt-1 text-[12px] leading-5 text-[color:var(--muted-foreground)]">
          Describe recurring work, emergency handling, approval boundaries, deadlines, reporting, and anything Company OS must never do automatically.
        </p>
        <Textarea
          value={session.operatingNotes}
          onChange={(event) => onNotes(event.target.value)}
          placeholder="Example: Resident messages are prepared in French and English but must be approved before sending. Payments, fines, legal notices, contracts and budget changes always require owner approval."
          className="mt-4 min-h-[168px] resize-y bg-[color:var(--muted)]/55 text-[13px] leading-5"
        />
        <div className="mt-4 flex flex-wrap items-center justify-between gap-3 border-t border-[color:var(--border)] pt-4">
          <p className="max-w-lg text-[11px] leading-4 text-[color:var(--muted-foreground)]">
            Accepted files are hashed, extracted on the server, and recorded in the Passport receipt chain. The browser keeps only an offline recovery copy.
          </p>
          <Button type="button" onClick={onGenerate} disabled={busy || !session.operatingNotes.trim()}>
            {busy ? <Loader2 className="size-4 animate-spin" aria-hidden /> : <ClipboardCheck className="size-4" strokeWidth={1.6} aria-hidden />}
            {busy ? "Reviewing evidence…" : "Review what we learned"}
          </Button>
        </div>
      </section>
    </>
  );
}

function WorkflowRow({ workflow, onChange }: { workflow: PassportWorkflow; onChange: (workflow: PassportWorkflow) => void }) {
  return (
    <div className="grid gap-3 border-b border-[color:var(--border)] py-4 last:border-b-0 md:grid-cols-[minmax(0,1.5fr)_minmax(120px,.7fr)_110px]">
      <Field label="Workflow">
        <Input value={workflow.title} onChange={(event) => onChange({ ...workflow, title: event.target.value })} className="bg-[color:var(--muted)]/55" />
      </Field>
      <Field label="Responsible role">
        <Input value={workflow.owner_role} onChange={(event) => onChange({ ...workflow, owner_role: event.target.value })} className="bg-[color:var(--muted)]/55 font-mono text-[11px]" />
      </Field>
      <Field label="Target">
        <Input value={workflow.sla_target} onChange={(event) => onChange({ ...workflow, sla_target: event.target.value })} className="bg-[color:var(--muted)]/55 font-mono text-[11px]" />
      </Field>
      <div className="md:col-span-3">
        <span className="inline-flex items-center gap-1.5 rounded-full border border-[color:var(--nd-warning)]/30 bg-[color:var(--nd-warning)]/[0.07] px-2 py-1 text-[10px] font-medium text-[color:var(--nd-warning)]">
          <UserRoundCheck className="size-3" strokeWidth={1.7} aria-hidden /> Human review before execution
        </span>
      </div>
    </div>
  );
}

function OperatingStage({
  session,
  onDraft,
  busy,
  onRegenerate,
}: {
  session: PassportSession;
  onDraft: (draft: PassportDraft) => void;
  busy: boolean;
  onRegenerate: () => void;
}) {
  const draft = session.draft;
  const gates = draft ? [...(draft.kpi_gates ?? []), ...(draft.risk_gates ?? [])] : [];
  return (
    <>
      <StageHeading
        eyebrow="03 · Operating model"
        title="Confirm what Company OS learned."
        description="These are proposed facts and workflows, not activated settings. Correct them now; every material change remains reviewable at go-live."
      />

      {!draft ? (
        <div className="rounded-lg border border-[color:var(--border)] bg-card p-8 text-center">
          <FileText className="mx-auto size-5 text-[color:var(--muted-foreground)]" strokeWidth={1.5} aria-hidden />
          <h3 className="mt-3 text-[14px] font-semibold text-foreground">No operating draft yet</h3>
          <p className="mx-auto mt-2 max-w-md text-[12px] leading-5 text-[color:var(--muted-foreground)]">Return to Evidence and add operating notes before generating the draft.</p>
        </div>
      ) : (
        <>
          <section className="rounded-lg border border-[color:var(--border)] bg-card p-5" aria-labelledby="learned-facts-heading">
            <div className="flex flex-wrap items-start justify-between gap-4">
              <div>
                <h3 id="learned-facts-heading" className="text-[14px] font-semibold text-foreground">What we learned</h3>
                <p className="mt-1 text-[12px] text-[color:var(--muted-foreground)]">Proposed from company identity, evidence names, and operating notes.</p>
              </div>
              <Button type="button" variant="outline" size="sm" onClick={onRegenerate} disabled={busy}>
                {busy ? <Loader2 className="size-3.5 animate-spin" aria-hidden /> : <RefreshCw className="size-3.5" strokeWidth={1.6} aria-hidden />}
                Generate again
              </Button>
            </div>
            <dl className="mt-5 grid gap-px overflow-hidden rounded-lg border border-[color:var(--border)] bg-[color:var(--border)] sm:grid-cols-2">
              {[
                ["Company", draft.company_name],
                ["Operating profile", draft.industry.replaceAll("_", " ")],
                ["Workflows proposed", String(draft.workflows.length)],
                ["Controls proposed", String(draft.policy_rules.length)],
              ].map(([label, value]) => (
                <div key={label} className="bg-card p-4">
                  <dt className="font-mono text-[9px] uppercase tracking-[0.1em] text-[color:var(--muted-foreground)]">{label}</dt>
                  <dd className="mt-1.5 text-[13px] font-medium capitalize text-foreground">{value}</dd>
                </div>
              ))}
            </dl>

            {gates.length ? (
              <div className="mt-5 border-t border-[color:var(--border)] pt-4">
                <p className="font-mono text-[9px] uppercase tracking-[0.1em] text-[color:var(--muted-foreground)]">Evidence requirements</p>
                <ul className="mt-2 space-y-2">
                  {gates.map((gate) => (
                    <li key={gate.id} className="flex items-start gap-2 text-[11.5px] leading-4">
                      {gate.satisfied ? (
                        <CheckCircle2 className="mt-0.5 size-3.5 shrink-0 text-[color:var(--nd-success)]" strokeWidth={1.8} aria-hidden />
                      ) : (
                        <AlertTriangle className="mt-0.5 size-3.5 shrink-0 text-[color:var(--nd-warning)]" strokeWidth={1.7} aria-hidden />
                      )}
                      <span className="text-foreground">{gate.label}</span>
                      {!gate.satisfied ? <span className="text-[color:var(--muted-foreground)]">— {gate.evidence_hint}</span> : null}
                    </li>
                  ))}
                </ul>
              </div>
            ) : null}
          </section>

          <section className="mt-6 rounded-lg border border-[color:var(--border)] bg-card p-5" aria-labelledby="proposed-workflows-heading">
            <h3 id="proposed-workflows-heading" className="text-[14px] font-semibold text-foreground">Proposed operating workflows</h3>
            <p className="mt-1 text-[12px] leading-5 text-[color:var(--muted-foreground)]">Review each responsibility and service target. The Passport keeps every workflow human-reviewed for this first activation.</p>
            <div className="mt-3">
              {draft.workflows.map((workflow, index) => (
                <WorkflowRow
                  key={`${workflow.title}-${index}`}
                  workflow={workflow}
                  onChange={(next) => onDraft({ ...draft, workflows: draft.workflows.map((item, itemIndex) => itemIndex === index ? next : item) })}
                />
              ))}
            </div>
          </section>
        </>
      )}
    </>
  );
}

function DecisionCard({
  icon: Icon,
  title,
  consequence,
  value,
  options,
  onChange,
}: {
  icon: LucideIcon;
  title: string;
  consequence: string;
  value: string;
  options: Array<{ value: string; label: string; description: string }>;
  onChange: (value: string) => void;
}) {
  return (
    <fieldset className="rounded-lg border border-[color:var(--border)] bg-card p-5">
      <legend className="sr-only">{title}</legend>
      <div className="flex items-start gap-3">
        <span className="flex size-8 shrink-0 items-center justify-center rounded-md border border-[color:var(--border)] text-[color:var(--muted-foreground)]">
          <Icon className="size-4" strokeWidth={1.6} aria-hidden />
        </span>
        <div>
          <h3 className="text-[13px] font-semibold text-foreground">{title}</h3>
          <p className="mt-1 text-[11.5px] leading-4 text-[color:var(--muted-foreground)]">{consequence}</p>
        </div>
      </div>
      <div className="mt-4 space-y-2">
        {options.map((option) => {
          const selected = value === option.value;
          return (
            <label
              key={option.value}
              className={cn(
                "flex min-h-14 cursor-pointer items-start gap-3 rounded-md border px-3 py-3 transition-colors focus-within:ring-2 focus-within:ring-ring/40",
                selected ? "border-primary/30 bg-primary/[0.05]" : "border-[color:var(--border)] hover:bg-[color:var(--muted)]/45",
              )}
            >
              <input
                type="radio"
                name={title}
                value={option.value}
                checked={selected}
                onChange={() => onChange(option.value)}
                className="mt-0.5 size-4 accent-[color:var(--primary)]"
              />
              <span>
                <span className="block text-[12px] font-medium text-foreground">{option.label}</span>
                <span className="mt-0.5 block text-[10.5px] leading-4 text-[color:var(--muted-foreground)]">{option.description}</span>
              </span>
            </label>
          );
        })}
      </div>
    </fieldset>
  );
}

function ControlsStage({ session, onDecision }: { session: PassportSession; onDecision: (key: keyof PassportSession["decisions"], value: string) => void }) {
  const decisions = session.decisions;
  const externalOptions = [
    { value: "draft_only", label: "Prepare drafts for approval", description: "Company OS may write a draft, but an authorized person sends it." },
    { value: "blocked", label: "Keep external messages blocked", description: "No outbound draft or send action is available during the pilot." },
  ];
  const authorityOptions = [
    { value: "human_approval", label: "Require an authorized approver", description: "The action stops until the required approval is recorded." },
    { value: "blocked", label: "Keep the action blocked", description: "The action cannot proceed during this Passport cycle." },
  ];
  return (
    <>
      <StageHeading
        eyebrow="04 · Controls & integrations"
        title="Decide where Company OS must stop."
        description="The Passport converts business authority into explicit controls. Confidence never replaces approval."
      />

      <div className="grid gap-4 md:grid-cols-2">
        <DecisionCard
          icon={MailCheck}
          title="External messages"
          consequence="This controls resident, customer, contractor, and board communications."
          value={decisions.externalMessages}
          options={externalOptions}
          onChange={(value) => onDecision("externalMessages", value)}
        />
        <DecisionCard
          icon={UserRoundCheck}
          title="Payments and refunds"
          consequence="Approval does not execute a payment; it only authorizes the separate governed workflow."
          value={decisions.paymentsAndRefunds}
          options={authorityOptions}
          onChange={(value) => onDecision("paymentsAndRefunds", value)}
        />
        <DecisionCard
          icon={ShieldCheck}
          title="Legal notices and fines"
          consequence="These actions can create legal or enforcement consequences."
          value={decisions.legalAndFines}
          options={[
            { value: "blocked", label: "Keep blocked", description: "A separate legal or board authorization is required before this capability is configured." },
          ]}
          onChange={(value) => onDecision("legalAndFines", value)}
        />
        <DecisionCard
          icon={LockKeyhole}
          title="Budgets and fee changes"
          consequence="A generated report or forecast cannot silently become an approved budget."
          value={decisions.budgetChanges}
          options={[
            { value: "blocked", label: "Keep blocked", description: "Budget and fee changes stay outside automatic execution." },
          ]}
          onChange={(value) => onDecision("budgetChanges", value)}
        />
        <div className="md:col-span-2">
          <DecisionCard
            icon={FolderOpen}
            title="Email and document connectors"
            consequence="Choose the maximum connector capability for the pilot. Individual connectors still require their own permission."
            value={decisions.connectorAccess}
            options={[
              { value: "read_and_draft", label: "Read approved sources and prepare drafts", description: "Recommended for the shadow period. Sending remains separately approved." },
              { value: "read_only", label: "Read-only evidence access", description: "Company OS may classify and report, but cannot prepare connector drafts." },
            ]}
            onChange={(value) => onDecision("connectorAccess", value)}
          />
        </div>
      </div>

      <div className="mt-6 flex items-start gap-3 rounded-lg border border-[color:var(--nd-success)]/25 bg-[color:var(--nd-success)]/[0.05] p-4">
        <ShieldCheck className="mt-0.5 size-4 shrink-0 text-[color:var(--nd-success)]" strokeWidth={1.7} aria-hidden />
        <div>
          <p className="text-[12px] font-semibold text-foreground">Safe first-activation policy</p>
          <p className="mt-1 text-[11.5px] leading-4 text-[color:var(--muted-foreground)]">
            Any inferred automatic execution is converted to human approval before the change set is applied. Duplicate policy rules are merged using the stricter decision.
          </p>
        </div>
      </div>
    </>
  );
}

function VerifyStage({
  session,
  onAuthority,
  onChangeSet,
  onApply,
  busy,
  postgresOk,
  receipt,
  onCopyToken,
  tokenCopied,
}: {
  session: PassportSession;
  onAuthority: (checked: boolean) => void;
  onChangeSet: (checked: boolean) => void;
  onApply: () => void;
  busy: boolean;
  postgresOk: boolean;
  receipt: ApplyReceipt | null;
  onCopyToken: () => void;
  tokenCopied: boolean;
}) {
  const draft = session.draft;
  const counts = changeSetCounts(draft);
  const gates = unsatisfiedRequiredGates(draft);
  const blockers = [...(draft?.missing_critical_items ?? []), ...gates.map((gate) => gate.label)];

  if (receipt) {
    return (
      <>
        <StageHeading
          eyebrow="05 · Commissioning receipt"
          title={`${session.identity.companyName} has a Company OS workspace.`}
          description="The workspace was created from the reviewed change set. Preserve the authority handoff and resolve any remaining operational exceptions before expanding automation."
        />
        <section className="rounded-lg border border-[color:var(--nd-success)]/30 bg-[color:var(--nd-success)]/[0.04] p-6" tabIndex={-1} data-testid="commissioning-receipt">
          <div className="flex items-start justify-between gap-4">
            <span className="flex size-10 items-center justify-center rounded-md border border-[color:var(--nd-success)]/30 text-[color:var(--nd-success)]">
              <BadgeCheck className="size-5" strokeWidth={1.7} aria-hidden />
            </span>
            <span className="rounded-full border border-[color:var(--nd-success)]/30 px-2 py-1 text-[10px] font-medium text-[color:var(--nd-success)]">Workspace created</span>
          </div>
          <dl className="mt-6 grid gap-px overflow-hidden rounded-lg border border-[color:var(--border)] bg-[color:var(--border)] sm:grid-cols-2">
            {[
              ["Company ID", receipt.companyId],
              ["Workspace", receipt.slug],
              ["Created", new Intl.DateTimeFormat(session.identity.preferredLocale, { dateStyle: "medium", timeStyle: "short" }).format(new Date(receipt.createdAt))],
              ["Skills imported", String(receipt.importedSkills)],
              ["Server receipt", receipt.serverReceiptHash || "Recorded"],
            ].map(([label, value]) => (
              <div key={label} className="bg-card p-4">
                <dt className="font-mono text-[9px] uppercase tracking-[0.1em] text-[color:var(--muted-foreground)]">{label}</dt>
                <dd className="mt-1.5 break-all font-mono text-[11px] text-foreground">{value}</dd>
              </div>
            ))}
          </dl>

          {receipt.oneTimeToken ? (
            <div className="mt-5 rounded-lg border border-[color:var(--nd-warning)]/30 bg-[color:var(--nd-warning)]/[0.07] p-4">
              <div className="flex items-start gap-3">
                <LockKeyhole className="mt-0.5 size-4 shrink-0 text-[color:var(--nd-warning)]" strokeWidth={1.7} aria-hidden />
                <div className="min-w-0 flex-1">
                  <p className="text-[12px] font-semibold text-foreground">Store the one-time owner credential now</p>
                  <p className="mt-1 text-[11px] leading-4 text-[color:var(--muted-foreground)]">Company OS does not preserve the plaintext credential after this response.</p>
                  <code className="mt-3 block overflow-x-auto rounded-md border border-[color:var(--border)] bg-background p-3 font-mono text-[10px] text-foreground">{receipt.oneTimeToken}</code>
                  <Button type="button" variant="outline" size="sm" className="mt-3" onClick={onCopyToken}>
                    {tokenCopied ? <Check className="size-3.5" aria-hidden /> : <Copy className="size-3.5" strokeWidth={1.6} aria-hidden />}
                    {tokenCopied ? "Copied" : `Copy ${receipt.ownerPrincipal || "owner"} credential`}
                  </Button>
                </div>
              </div>
            </div>
          ) : null}

          <div className="mt-6 flex flex-wrap gap-3 border-t border-[color:var(--border)] pt-5">
            <Button asChild>
              <Link href={session.industryPackId ? `/workspace/hire?pack=${encodeURIComponent(session.industryPackId)}` : "/workspace/hire"}>
                Hire your starter team <ArrowRight className="size-4" strokeWidth={1.6} aria-hidden />
              </Link>
            </Button>
            <Button asChild variant="outline"><Link href="/workspace/start">Open company workspace</Link></Button>
            <Button asChild variant="outline"><Link href="/workspace/runs">View run receipts</Link></Button>
          </div>
        </section>
      </>
    );
  }

  return (
    <>
      <StageHeading
        eyebrow="05 · Verified go-live"
        title="Review exactly what Company OS will create."
        description="Activation is a controlled change, not a final questionnaire button. Confirm the change set, authority, and remaining exceptions before creating the workspace."
      />

      <section className="rounded-lg border border-[color:var(--border)] bg-card" aria-labelledby="change-set-heading">
        <div className="border-b border-[color:var(--border)] p-5">
          <div className="flex flex-wrap items-start justify-between gap-4">
            <div>
              <h3 id="change-set-heading" className="text-[14px] font-semibold text-foreground">What Company OS will create</h3>
              <p className="mt-1 text-[12px] text-[color:var(--muted-foreground)]">Safe-normalized preview from the accepted Passport draft.</p>
            </div>
            <span className="rounded-full border border-primary/25 bg-primary/[0.05] px-2 py-1 text-[10px] font-medium text-primary">Change set ready</span>
          </div>
        </div>
        <div className="grid gap-px bg-[color:var(--border)] sm:grid-cols-4">
          {[
            ["Workflows", counts.workflows],
            ["Policy rules", counts.policies],
            ["Human controls", counts.controls],
            ["Exceptions", counts.exceptions],
          ].map(([label, value]) => (
            <div key={label} className="bg-card p-4">
              <p className="font-serif text-[26px] tabular-nums text-foreground">{value}</p>
              <p className="mt-1 text-[10.5px] text-[color:var(--muted-foreground)]">{label}</p>
            </div>
          ))}
        </div>
        {draft ? (
          <div className="p-5">
            <details className="group" open>
              <summary className="flex cursor-pointer list-none items-center justify-between text-[12px] font-semibold text-foreground [&::-webkit-details-marker]:hidden">
                Operating model
                <span className="font-mono text-[9px] font-normal uppercase tracking-[0.08em] text-[color:var(--muted-foreground)]">{draft.workflows.length} create</span>
              </summary>
              <ul className="mt-3 divide-y divide-[color:var(--border)] border-y border-[color:var(--border)]">
                {draft.workflows.map((workflow) => (
                  <li key={workflow.title} className="flex flex-wrap items-center justify-between gap-2 py-3 text-[11.5px]">
                    <span className="font-medium text-foreground">{workflow.title}</span>
                    <span className="font-mono text-[9.5px] text-[color:var(--muted-foreground)]">{workflow.owner_role} · {workflow.sla_target} · human review</span>
                  </li>
                ))}
              </ul>
            </details>
            <details className="group mt-5">
              <summary className="flex cursor-pointer list-none items-center justify-between text-[12px] font-semibold text-foreground [&::-webkit-details-marker]:hidden">
                Authority and policy controls
                <span className="font-mono text-[9px] font-normal uppercase tracking-[0.08em] text-[color:var(--muted-foreground)]">{draft.policy_rules.length} create</span>
              </summary>
              <ul className="mt-3 divide-y divide-[color:var(--border)] border-y border-[color:var(--border)]">
                {draft.policy_rules.map((rule, index) => (
                  <li key={`${rule.action_type}-${index}`} className="flex flex-wrap items-center justify-between gap-2 py-3 text-[11.5px]">
                    <span className="font-mono text-[10.5px] text-foreground">{rule.action_type}</span>
                    <span className={cn("rounded-full border px-2 py-0.5 text-[9.5px] font-medium", rule.decision_mode === "blocked" ? "border-destructive/25 text-destructive" : "border-[color:var(--nd-warning)]/30 text-[color:var(--nd-warning)]")}>{rule.decision_mode === "blocked" ? "Blocked" : "Human approval"}</span>
                  </li>
                ))}
              </ul>
            </details>
          </div>
        ) : null}
      </section>

      {blockers.length ? (
        <section className="mt-5 rounded-lg border border-[color:var(--nd-warning)]/30 bg-[color:var(--nd-warning)]/[0.07] p-4" aria-labelledby="activation-blockers-heading">
          <div className="flex items-start gap-3">
            <AlertTriangle className="mt-0.5 size-4 shrink-0 text-[color:var(--nd-warning)]" strokeWidth={1.7} aria-hidden />
            <div>
              <h3 id="activation-blockers-heading" className="text-[12px] font-semibold text-foreground">Activation needs more evidence</h3>
              <ul className="mt-2 space-y-1 text-[11px] leading-4 text-[color:var(--muted-foreground)]">
                {blockers.map((blocker) => <li key={blocker}>• {blocker.replaceAll("_", " ")}</li>)}
              </ul>
            </div>
          </div>
        </section>
      ) : null}

      {!postgresOk ? (
        <div className="mt-5 flex items-start gap-3 rounded-lg border border-destructive/25 bg-destructive/[0.05] p-4">
          <AlertTriangle className="mt-0.5 size-4 shrink-0 text-destructive" strokeWidth={1.7} aria-hidden />
          <div>
            <p className="text-[12px] font-semibold text-foreground">Activation stopped safely</p>
            <p className="mt-1 text-[11px] leading-4 text-[color:var(--muted-foreground)]">The Company OS database is not ready. Your Passport remains saved; restore system health before activation.</p>
          </div>
        </div>
      ) : null}

      <section className="mt-6 rounded-lg border border-[color:var(--border)] bg-card p-5" aria-labelledby="authorization-heading">
        <h3 id="authorization-heading" className="text-[14px] font-semibold text-foreground">Authorization</h3>
        <p className="mt-1 text-[12px] leading-5 text-[color:var(--muted-foreground)]">Both confirmations are required. They are intentionally separate.</p>
        <div className="mt-4 space-y-3">
          <label className="flex cursor-pointer items-start gap-3 rounded-md border border-[color:var(--border)] p-3 focus-within:ring-2 focus-within:ring-ring/40">
            <input type="checkbox" checked={session.changeSetConfirmed} onChange={(event) => onChangeSet(event.target.checked)} className="mt-0.5 size-4 accent-[color:var(--primary)]" />
            <span>
              <span className="block text-[12px] font-medium text-foreground">I reviewed the proposed workflows and controls.</span>
              <span className="mt-0.5 block text-[10.5px] leading-4 text-[color:var(--muted-foreground)]">This confirms the change set—not permission for unattended external or financial action.</span>
            </span>
          </label>
          <label className="flex cursor-pointer items-start gap-3 rounded-md border border-[color:var(--border)] p-3 focus-within:ring-2 focus-within:ring-ring/40">
            <input type="checkbox" checked={session.authorityConfirmed} onChange={(event) => onAuthority(event.target.checked)} className="mt-0.5 size-4 accent-[color:var(--primary)]" />
            <span>
              <span className="block text-[12px] font-medium text-foreground">I am authorized to create this company workspace.</span>
              <span className="mt-0.5 block text-[10.5px] leading-4 text-[color:var(--muted-foreground)]">The owner credential is issued once and must be handed off securely.</span>
            </span>
          </label>
        </div>
        <Button
          type="button"
          className="mt-5 w-full sm:w-auto"
          disabled={busy || !postgresOk || !canAdvanceFrom(session, "verify")}
          onClick={onApply}
          data-testid="passport-activate"
        >
          {busy ? <Loader2 className="size-4 animate-spin" aria-hidden /> : <ShieldCheck className="size-4" strokeWidth={1.7} aria-hidden />}
          {busy ? "Creating workspace…" : "Authorize and create workspace"}
        </Button>
      </section>
    </>
  );
}

function PassportInspector({ session, savedAt }: { session: PassportSession; savedAt: string }) {
  const states = PASSPORT_STAGES.map((stage) => stageState(session, stage.id));
  const verified = states.filter((state) => state === "verified").length;
  const currentState = stageState(session, session.currentStage);
  const missing = session.currentStage === "identity"
    ? [...identityMissing(session.identity), ...documentBrandingMissing(session.documentBranding)]
    : session.currentStage === "verify"
      ? [...(session.draft?.missing_critical_items ?? []), ...unsatisfiedRequiredGates(session.draft).map((gate) => gate.label)]
      : [];
  return (
    <aside className="hidden min-h-0 w-[320px] shrink-0 overflow-y-auto border-l border-[color:var(--border)] bg-background xl:block" aria-label="Passport readiness and evidence">
      <div className="sticky top-0 p-5">
        <div className="flex items-center justify-between gap-4">
          <p className="font-mono text-[10px] uppercase tracking-[0.12em] text-[color:var(--muted-foreground)]">Readiness</p>
          <StageStatus state={currentState} />
        </div>
        <div className="mt-4 flex items-end justify-between gap-4 border-b border-[color:var(--border)] pb-5">
          <p className="font-serif text-[40px] leading-none tabular-nums text-foreground">{verified}<span className="text-[20px] text-[color:var(--muted-foreground)]">/{PASSPORT_STAGES.length}</span></p>
          <p className="max-w-[130px] text-right text-[10.5px] leading-4 text-[color:var(--muted-foreground)]">checkpoints evidence-ready</p>
        </div>

        <section className="mt-5" aria-labelledby="passport-source-summary">
          <h3 id="passport-source-summary" className="text-[11px] font-semibold text-foreground">Where this came from</h3>
          <dl className="mt-3 space-y-3 text-[11px]">
            <div className="flex items-center justify-between gap-3"><dt className="text-[color:var(--muted-foreground)]">Company facts</dt><dd className="font-mono tabular-nums text-foreground">{Object.values(session.identity).filter(Boolean).length}</dd></div>
            <div className="flex items-center justify-between gap-3"><dt className="text-[color:var(--muted-foreground)]">Evidence staged</dt><dd className="font-mono tabular-nums text-foreground">{session.evidence.length}</dd></div>
            <div className="flex items-center justify-between gap-3"><dt className="text-[color:var(--muted-foreground)]">Workflows proposed</dt><dd className="font-mono tabular-nums text-foreground">{session.draft?.workflows.length ?? 0}</dd></div>
            <div className="flex items-center justify-between gap-3"><dt className="text-[color:var(--muted-foreground)]">Policy controls</dt><dd className="font-mono tabular-nums text-foreground">{session.draft?.policy_rules.length ?? 0}</dd></div>
          </dl>
        </section>

        <section className="mt-6 border-t border-[color:var(--border)] pt-5" aria-labelledby="missing-requirements-heading">
          <h3 id="missing-requirements-heading" className="text-[11px] font-semibold text-foreground">{missing.length ? "Needs your decision" : "Current checkpoint"}</h3>
          {missing.length ? (
            <ul className="mt-3 space-y-2">
              {missing.map((item) => (
                <li key={item} className="flex items-start gap-2 text-[10.5px] leading-4 text-[color:var(--muted-foreground)]">
                  <AlertTriangle className="mt-0.5 size-3 shrink-0 text-[color:var(--nd-warning)]" strokeWidth={1.7} aria-hidden />
                  <span className="capitalize">{item.replaceAll("_", " ")}</span>
                </li>
              ))}
            </ul>
          ) : (
            <p className="mt-2 text-[10.5px] leading-4 text-[color:var(--muted-foreground)]">No unresolved requirement is visible for this checkpoint.</p>
          )}
        </section>

        <div className="mt-6 flex items-center gap-2 border-t border-[color:var(--border)] pt-4 text-[10px] text-[color:var(--muted-foreground)]">
          <CheckCircle2 className="size-3 text-[color:var(--nd-success)]" strokeWidth={1.7} aria-hidden />
          <span>{savedAt ? (savedAt.includes("copy") || savedAt.includes("Company OS") ? savedAt : `Saved ${savedAt}`) : "Preparing durable Passport…"}</span>
        </div>
      </div>
    </aside>
  );
}

export function CompanyPassportOnboarding() {
  const { apiBase, companies, postgresOk, setCompanyId, refreshWorkspace } = useWorkspace();
  const [session, setSession] = useState<PassportSession>(EMPTY_PASSPORT_SESSION);
  const [hydrated, setHydrated] = useState(false);
  const [savedAt, setSavedAt] = useState("");
  const [busy, setBusy] = useState<"draft" | "apply" | null>(null);
  const [importBusy, setImportBusy] = useState<"approve" | "rollback" | null>(null);
  const [error, setError] = useState("");
  const [receipt, setReceipt] = useState<ApplyReceipt | null>(null);
  const [tokenCopied, setTokenCopied] = useState(false);
  const [passportId, setPassportId] = useState<string | null>(null);
  const [passportVersion, setPassportVersion] = useState<number | null>(null);
  const [durableReady, setDurableReady] = useState(false);
  const receiptRef = useRef<HTMLDivElement | null>(null);
  const workingSheetRef = useRef<HTMLElement | null>(null);
  const passportIdRef = useRef<string | null>(null);
  const passportVersionRef = useRef<number | null>(null);
  const sessionRef = useRef<PassportSession>(EMPTY_PASSPORT_SESSION);
  const lastServerSnapshotRef = useRef("");
  const saveQueueRef = useRef<Promise<void>>(Promise.resolve());

  useEffect(() => {
    try {
      const raw = window.localStorage.getItem(STORAGE_KEY);
      if (raw) setSession(mergeStoredSession(JSON.parse(raw)));
    } catch {
      window.localStorage.removeItem(STORAGE_KEY);
    } finally {
      setHydrated(true);
    }
  }, []);

  useEffect(() => {
    sessionRef.current = session;
  }, [session]);

  useEffect(() => {
    passportIdRef.current = passportId;
  }, [passportId]);

  useEffect(() => {
    passportVersionRef.current = passportVersion;
  }, [passportVersion]);

  useEffect(() => {
    if (!hydrated || !postgresOk || durableReady || receipt) return;
    let cancelled = false;
    async function hydrateDurablePassport() {
      try {
        const storedId = window.localStorage.getItem(SERVER_SESSION_KEY);
        let response = await fetch(
          storedId
            ? `${apiBase}/api/company/passports/${encodeURIComponent(storedId)}`
            : `${apiBase}/api/company/passports`,
          storedId
            ? { method: "GET", cache: "no-store" }
            : {
                method: "POST",
                headers: { "Content-Type": "application/json" },
                body: JSON.stringify({ session: sessionRef.current }),
              },
        );
        if (response.status === 404 && storedId) {
          window.localStorage.removeItem(SERVER_SESSION_KEY);
          response = await fetch(`${apiBase}/api/company/passports`, {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ session: sessionRef.current }),
          });
        }
        const body = await readJsonResponse<DurablePassportResponse>(response);
        if (!response.ok || !body.id || !body.session) {
          throw new Error(body.error ?? body.message ?? `Could not resume the Company Passport (${response.status}).`);
        }
        if (cancelled) return;
        const next = mergeStoredSession(body.session);
        const snapshot = JSON.stringify(next);
        passportIdRef.current = body.id;
        passportVersionRef.current = body.version;
        lastServerSnapshotRef.current = snapshot;
        window.localStorage.setItem(SERVER_SESSION_KEY, body.id);
        setPassportId(body.id);
        setPassportVersion(body.version);
        setSession(next);
        setSavedAt("saved to Company OS");
        setDurableReady(true);
      } catch (cause) {
        if (!cancelled) {
          setError(customerSafeError(cause));
          setDurableReady(false);
        }
      }
    }
    void hydrateDurablePassport();
    return () => {
      cancelled = true;
    };
  }, [apiBase, durableReady, hydrated, postgresOk, receipt]);

  async function persistPassport(next: PassportSession, force = false): Promise<number | null> {
    const id = passportIdRef.current;
    const expectedVersion = passportVersionRef.current;
    if (!id || expectedVersion === null) return null;
    const snapshot = JSON.stringify(next);
    if (!force && snapshot === lastServerSnapshotRef.current) return expectedVersion;
    const response = await fetch(`${apiBase}/api/company/passports/${encodeURIComponent(id)}`, {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ version: expectedVersion, session: next }),
    });
    const body = await readJsonResponse<DurablePassportResponse>(response);
    if (!response.ok) {
      if (response.status === 409 && body.current?.session) {
        const current = mergeStoredSession(body.current.session);
        passportVersionRef.current = body.current.version;
        lastServerSnapshotRef.current = JSON.stringify(current);
        setPassportVersion(body.current.version);
        setSession(current);
      }
      throw new Error(body.message ?? body.error ?? `Could not save the Company Passport (${response.status}).`);
    }
    passportVersionRef.current = body.version;
    lastServerSnapshotRef.current = snapshot;
    setPassportVersion(body.version);
    setSavedAt(new Intl.DateTimeFormat(next.identity.preferredLocale, { hour: "numeric", minute: "2-digit" }).format(new Date()));
    return body.version;
  }

  async function refreshDurablePassport(): Promise<PassportSession> {
    if (!passportIdRef.current) throw new Error("The durable Company Passport is not ready.");
    const response = await fetch(
      `${apiBase}/api/company/passports/${encodeURIComponent(passportIdRef.current)}`,
      { cache: "no-store" },
    );
    const body = await readJsonResponse<DurablePassportResponse>(response);
    if (!response.ok || !body.session) {
      throw new Error(body.error ?? body.message ?? "The Company Passport could not be refreshed.");
    }
    const next = mergeStoredSession(body.session);
    passportVersionRef.current = body.version;
    sessionRef.current = next;
    lastServerSnapshotRef.current = JSON.stringify(next);
    setPassportVersion(body.version);
    setSession(next);
    return next;
  }

  useEffect(() => {
    if (!hydrated || receipt || importBusy) return;
    const timer = window.setTimeout(() => {
      const serializable = { ...session, evidence: session.evidence.map((item) => ({ ...item })) };
      window.localStorage.setItem(STORAGE_KEY, JSON.stringify(serializable));
      if (!durableReady) {
        setSavedAt("offline recovery copy");
        return;
      }
      saveQueueRef.current = saveQueueRef.current
        .then(async () => {
          await persistPassport(serializable);
        })
        .catch((cause) => {
          setError(customerSafeError(cause));
        });
    }, 650);
    return () => window.clearTimeout(timer);
  }, [durableReady, hydrated, importBusy, receipt, session]);

  useEffect(() => {
    workingSheetRef.current?.scrollTo({ top: 0, behavior: "auto" });
  }, [session.currentStage, receipt, error]);

  const safeSession = useMemo(
    () => session.draft ? { ...session, draft: normalizePassportDraft(session.draft, session.decisions) } : session,
    [session],
  );
  const currentIndex = stageIndex(session.currentStage);
  const currentState = stageState(safeSession, session.currentStage);

  function updateSession(update: Partial<PassportSession>) {
    setError("");
    setSession((current) => {
      const next = { ...current, ...update };
      sessionRef.current = next;
      return next;
    });
  }

  async function stageFiles(files: FileList | null): Promise<boolean> {
    if (!files?.length) return false;
    setError("");
    if (durableReady && passportIdRef.current) {
      try {
        await saveQueueRef.current;
        await persistPassport(sessionRef.current);
        for (const file of Array.from(files)) {
          const form = new FormData();
          form.append("version", String(passportVersionRef.current));
          form.append("file", file, file.name);
          const response = await fetch(
            `${apiBase}/api/company/passports/${encodeURIComponent(passportIdRef.current)}/evidence`,
            { method: "POST", body: form },
          );
          const body = await readJsonResponse<{
            version?: number;
            error?: string;
            evidence?: StagedEvidence & { extractedText?: string };
          }>(response);
          if (!response.ok || !body.evidence || body.version === undefined) {
            throw new Error(body.error ?? `Could not extract ${file.name} (${response.status}).`);
          }
          passportVersionRef.current = body.version;
          setPassportVersion(body.version);
          setSession((current) => {
            const next = {
              ...current,
              evidence: [...current.evidence.filter((item) => item.id !== body.evidence!.id), body.evidence!],
              extractedText: [current.extractedText, body.evidence!.extractedText].filter(Boolean).join("\n\n"),
            };
            sessionRef.current = next;
            return next;
          });
        }
        return true;
      } catch (cause) {
        setError(customerSafeError(cause));
        return false;
      }
    }

    const additions: StagedEvidence[] = [];
    const textParts: string[] = [];
    for (const file of Array.from(files)) {
      const extension = file.name.split(".").pop()?.toLowerCase() ?? "";
      const readable = file.type.startsWith("text/") || ["txt", "csv"].includes(extension);
      additions.push({
        id: globalThis.crypto?.randomUUID?.() ?? `${Date.now()}-${file.name}`,
        name: file.name,
        size: file.size,
        kind: file.type || extension || "document",
        status: readable ? "read" : "needs_server_extraction",
      });
      if (readable && file.size <= 1_000_000) {
        try {
          textParts.push(`Source: ${file.name}\n${await file.text()}`);
        } catch {
          // The filename still remains staged and visibly requires extraction.
        }
      }
    }
    setSession((current) => {
      const next = {
        ...current,
        evidence: [...current.evidence, ...additions],
        extractedText: [current.extractedText, ...textParts].filter(Boolean).join("\n\n"),
      };
      sessionRef.current = next;
      return next;
    });
    return true;
  }

  async function stageBrandingFiles(files: FileList | null): Promise<void> {
    const names = Array.from(files ?? [])
      .map((file) => file.name.trim())
      .filter(Boolean);
    if (!names.length) return;
    const staged = await stageFiles(files);
    if (!staged) return;
    const current = sessionRef.current;
    const existing = current.documentBranding.reference_evidence_names;
    const reference_evidence_names = [...new Set([...existing, ...names])].slice(0, 16);
    const next: PassportSession = {
      ...current,
      documentBranding: {
        ...current.documentBranding,
        mode: "reference_invoice",
        status: "pending_review",
        reference_evidence_names,
      },
    };
    sessionRef.current = next;
    setSession(next);
  }

  async function uploadDurableEvidence(files: File[]): Promise<Array<{ evidence: StagedEvidence; created: boolean }>> {
    if (!durableReady || !passportIdRef.current || passportVersionRef.current === null) {
      throw new Error("A durable Company Passport connection is required before evidence can be imported.");
    }
    const uploaded: Array<{ evidence: StagedEvidence; created: boolean }> = [];
    for (const file of files) {
      const form = new FormData();
      form.append("version", String(passportVersionRef.current));
      form.append("file", file, file.name);
      const response = await fetch(
        `${apiBase}/api/company/passports/${encodeURIComponent(passportIdRef.current)}/evidence`,
        { method: "POST", body: form },
      );
      const body = await readJsonResponse<{
        version?: number;
        error?: string;
        evidence?: StagedEvidence;
        created?: boolean;
      }>(response);
      if (!response.ok || !body.evidence || body.version === undefined) {
        throw new Error(body.error ?? `Could not import ${file.name} (${response.status}).`);
      }
      passportVersionRef.current = body.version;
      setPassportVersion(body.version);
      uploaded.push({ evidence: body.evidence, created: body.created === true });
    }
    return uploaded;
  }

  async function removeUploadedEvidence(evidenceIds: string[]): Promise<void> {
    if (!passportIdRef.current || passportVersionRef.current === null) return;
    for (const evidenceId of [...evidenceIds].reverse()) {
      const response: Response = await fetch(
        `${apiBase}/api/company/passports/${encodeURIComponent(passportIdRef.current)}/evidence/${encodeURIComponent(evidenceId)}`,
        {
          method: "DELETE",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ version: passportVersionRef.current }),
        },
      );
      const body: { version?: number } = await readJsonResponse<{ version?: number }>(response);
      if (!response.ok || body.version === undefined) return;
      passportVersionRef.current = body.version;
      setPassportVersion(body.version);
    }
  }

  async function approveExistingBusinessImport(files: File[], review: ExistingBusinessImportReview) {
    if (!durableReady || !passportIdRef.current || passportVersionRef.current === null) {
      throw new Error("A durable Company Passport connection is required to issue an import receipt.");
    }
    const selectedFiles = review.files
      .filter((file) => file.selected && file.selectable && file.risk !== "secret")
      .map((planned) => files[planned.sourceIndex])
      .filter((file): file is File => Boolean(file));
    if (!selectedFiles.length || selectedFiles.length !== review.files.filter((file) => file.selected).length) {
      throw new Error("The selected folder files are no longer available. Choose the folder again and review the selection.");
    }
    if (review.approvalBlockers.length || !review.commissioningApproved) {
      throw new Error("Complete the import review and explicit approval before ingestion.");
    }

    setImportBusy("approve");
    setError("");
    const uploadedIds: string[] = [];
    const cleanupEvidenceIds: string[] = [];
    let approvalCommitted = false;
    try {
      await saveQueueRef.current;
      const currentSelection = sessionRef.current.existingBusiness;
      if (!currentSelection || currentSelection.choice !== "create_new") {
        throw new Error("Choose Create a new company before approving the selective import.");
      }
      const next: PassportSession = {
        ...sessionRef.current,
        existingBusiness: { ...currentSelection, review },
      };
      sessionRef.current = next;
      setSession(next);
      const version = await persistPassport(next, true);
      if (version === null) throw new Error("The Company Passport review could not be saved.");

      const uploaded = await uploadDurableEvidence(selectedFiles);
      uploadedIds.push(...uploaded.map((item) => item.evidence.id));
      cleanupEvidenceIds.push(...uploaded.filter((item) => item.created).map((item) => item.evidence.id));
      const response = await fetch(
        `${apiBase}/api/company/passports/${encodeURIComponent(passportIdRef.current)}/import-review`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ version: passportVersionRef.current, evidence_ids: uploadedIds }),
        },
      );
      const body = await readJsonResponse<{ version?: number; error?: string; message?: string }>(response);
      if (!response.ok || body.version === undefined) {
        throw new Error(body.message ?? body.error ?? `The import review could not be approved (${response.status}).`);
      }
      approvalCommitted = true;
      passportVersionRef.current = body.version;
      setPassportVersion(body.version);
      await refreshDurablePassport();
      setSavedAt("import receipt issued");
    } catch (cause) {
      if (!approvalCommitted && cleanupEvidenceIds.length) {
        await removeUploadedEvidence(cleanupEvidenceIds);
        try { await refreshDurablePassport(); } catch { /* Preserve the original approval error. */ }
      }
      setError(customerSafeError(cause));
      throw cause;
    } finally {
      setImportBusy(null);
    }
  }

  async function rollbackExistingBusinessImport() {
    if (!durableReady || !passportIdRef.current || passportVersionRef.current === null) {
      throw new Error("The durable Company Passport is not ready for rollback.");
    }
    setImportBusy("rollback");
    setError("");
    try {
      await saveQueueRef.current;
      const response = await fetch(
        `${apiBase}/api/company/passports/${encodeURIComponent(passportIdRef.current)}/import-review`,
        {
          method: "DELETE",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ version: passportVersionRef.current }),
        },
      );
      const body = await readJsonResponse<{ version?: number; error?: string; message?: string }>(response);
      if (!response.ok || body.version === undefined) {
        throw new Error(body.message ?? body.error ?? `The import rollback failed (${response.status}).`);
      }
      passportVersionRef.current = body.version;
      setPassportVersion(body.version);
      await refreshDurablePassport();
      setSavedAt("rollback receipt issued");
    } catch (cause) {
      setError(customerSafeError(cause));
      throw cause;
    } finally {
      setImportBusy(null);
    }
  }

  async function removeEvidence(evidenceId: string) {
    if (!durableReady || !passportIdRef.current || passportVersionRef.current === null) {
      const current = sessionRef.current;
      const nextEvidence = current.evidence.filter((item) => item.id !== evidenceId);
      updateSession({
        evidence: nextEvidence,
        documentBranding: current.documentBranding.mode === "reference_invoice"
          ? {
            ...current.documentBranding,
            reference_evidence_names: current.documentBranding.reference_evidence_names.filter((name) => nextEvidence.some((item) => item.name === name)),
          }
          : current.documentBranding,
      });
      return;
    }
    setError("");
    try {
      await saveQueueRef.current;
      await persistPassport(sessionRef.current);
      const response = await fetch(
        `${apiBase}/api/company/passports/${encodeURIComponent(passportIdRef.current)}/evidence/${encodeURIComponent(evidenceId)}`,
        {
          method: "DELETE",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ version: passportVersionRef.current }),
        },
      );
      const body = await readJsonResponse<{ version?: number; error?: string }>(response);
      if (!response.ok || body.version === undefined) {
        throw new Error(body.error ?? `Could not remove the evidence item (${response.status}).`);
      }
      const refreshed = await fetch(
        `${apiBase}/api/company/passports/${encodeURIComponent(passportIdRef.current)}`,
        { cache: "no-store" },
      );
      const durable = await readJsonResponse<DurablePassportResponse>(refreshed);
      if (!refreshed.ok || !durable.session) {
        throw new Error(durable.error ?? "Evidence was removed, but the Passport could not be refreshed.");
      }
      const next = mergeStoredSession(durable.session);
      if (next.documentBranding.mode === "reference_invoice") {
        const evidenceNames = new Set(next.evidence.map((item) => item.name));
        next.documentBranding = {
          ...next.documentBranding,
          reference_evidence_names: next.documentBranding.reference_evidence_names.filter((name) => evidenceNames.has(name)),
        };
      }
      passportVersionRef.current = durable.version;
      lastServerSnapshotRef.current = JSON.stringify(next);
      setPassportVersion(durable.version);
      sessionRef.current = next;
      setSession(next);
    } catch (cause) {
      setError(customerSafeError(cause));
    }
  }

  async function generateDraft() {
    setBusy("draft");
    setError("");
    try {
      await saveQueueRef.current;
      const durableVersion = await persistPassport(sessionRef.current, true);
      const transcript = buildOnboardingTranscript(sessionRef.current);
      const response = await fetch(`${apiBase}/api/company/onboarding/draft`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          transcript,
          vertical_template: industryTemplate(sessionRef.current.identity.industry),
          pack_contract_id: "",
          company_name: sessionRef.current.identity.companyName,
          session_id: passportIdRef.current,
          session_version: durableVersion,
        }),
      });
      const body = await readJsonResponse<{ draft?: PassportDraft; error?: string; session_version?: number }>(response);
      if (!response.ok || !body.draft) throw new Error(body.error ?? `Could not generate the operating draft (${response.status}).`);
      const draft = normalizePassportDraft(body.draft, session.decisions);
      if (body.session_version !== undefined) {
        passportVersionRef.current = body.session_version;
        setPassportVersion(body.session_version);
      }
      setSession((current) => ({ ...current, draft, currentStage: "operating" }));
    } catch (cause) {
      setError(customerSafeError(cause));
    } finally {
      setBusy(null);
    }
  }

  async function applyPassport() {
    const draft = safeSession.draft;
    if (!draft || !canAdvanceFrom(safeSession, "verify")) return;
    setBusy("apply");
    setError("");
    try {
      await saveQueueRef.current;
      const durableVersion = await persistPassport(safeSession, true);
      if (!passportIdRef.current || durableVersion === null) {
        throw new Error("The durable Company Passport is not ready. Restore the database connection before activation.");
      }
      const response = await fetch(`${apiBase}/api/company/onboarding/apply`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          draft,
          display_name: session.identity.companyName,
          session_id: passportIdRef.current,
          session_version: durableVersion,
        }),
      });
      const body = await readJsonResponse<{
        company_id?: string;
        slug?: string;
        error?: string;
        message?: string;
        blockers?: string[];
        commissioning_receipt_hash?: string;
        bootstrap?: {
          imported?: number;
          governance?: { owner_principal?: string; principal_token?: string };
        };
      }>(response);
      if (!response.ok || !body.company_id) {
        const detail = body.blockers?.length ? ` ${body.blockers.join("; ")}` : "";
        throw new Error(`${body.message ?? body.error ?? `Activation failed (${response.status}).`}${detail}`);
      }
      const nextReceipt: ApplyReceipt = {
        companyId: body.company_id,
        slug: body.slug ?? "",
        createdAt: new Date().toISOString(),
        importedSkills: body.bootstrap?.imported ?? 0,
        ownerPrincipal: body.bootstrap?.governance?.owner_principal ?? "owner",
        oneTimeToken: body.bootstrap?.governance?.principal_token ?? "",
        serverReceiptHash: body.commissioning_receipt_hash ?? "",
      };
      setReceipt(nextReceipt);
      setCompanyId(body.company_id);
      window.localStorage.removeItem(STORAGE_KEY);
      window.localStorage.removeItem(SERVER_SESSION_KEY);
      await refreshWorkspace();
      window.setTimeout(() => receiptRef.current?.focus(), 0);
    } catch (cause) {
      setError(customerSafeError(cause));
    } finally {
      setBusy(null);
    }
  }

  function goForward() {
    if (!canAdvanceFrom(safeSession, session.currentStage)) return;
    updateSession({ currentStage: nextStage(session.currentStage) });
  }

  async function verifyExistingCompanyBinding(companyId: string) {
    const governanceSessionRequest = {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ companyId }),
    };
    const response = await fetch("/api/governance-session", governanceSessionRequest);
    const body = await readJsonResponse<{ active?: boolean; company_id?: string; error?: string; detail?: string }>(response);
    if (!response.ok || body.active !== true || body.company_id !== companyId) {
      throw new Error(body.detail ?? body.error ?? `Could not verify this company binding (${response.status}).`);
    }
    setCompanyId(companyId);
    await refreshWorkspace();
  }

  function renderStage() {
    if (session.currentStage === "identity") {
      return (
        <IdentityStage
          session={session}
          companies={companies}
          onMode={(mode) => updateSession({ mode })}
          onIdentity={(identity) => updateSession({
            identity,
            industryPackId: industryPackId(identity.industry, identity.companyName),
            industryPackVersion: INDUSTRY_PACK_VERSION,
          })}
          onDocumentBranding={(documentBranding) => updateSession({ documentBranding })}
          onReferenceFiles={stageBrandingFiles}
          onExistingBusiness={(existingBusiness) => updateSession({ existingBusiness })}
          onVerifyCompany={verifyExistingCompanyBinding}
          durableReady={durableReady}
          importBusy={importBusy}
          onApproveImport={approveExistingBusinessImport}
          onRollbackImport={rollbackExistingBusinessImport}
        />
      );
    }
    if (session.currentStage === "evidence") {
      return (
        <EvidenceStage
          session={session}
          onNotes={(operatingNotes) => updateSession({ operatingNotes })}
          onFiles={(files) => void stageFiles(files)}
          onRemove={(id) => { void removeEvidence(id); }}
          busy={busy === "draft"}
          onGenerate={() => void generateDraft()}
        />
      );
    }
    if (session.currentStage === "operating") {
      return (
        <OperatingStage
          session={safeSession}
          onDraft={(draft) => updateSession({ draft })}
          busy={busy === "draft"}
          onRegenerate={() => void generateDraft()}
        />
      );
    }
    if (session.currentStage === "controls") {
      return (
        <ControlsStage
          session={safeSession}
          onDecision={(key, value) => updateSession({ decisions: { ...session.decisions, [key]: value } })}
        />
      );
    }
    return (
      <div ref={receiptRef} tabIndex={receipt ? -1 : undefined}>
        <VerifyStage
          session={safeSession}
          onAuthority={(authorityConfirmed) => updateSession({ authorityConfirmed })}
          onChangeSet={(changeSetConfirmed) => updateSession({ changeSetConfirmed })}
          onApply={() => void applyPassport()}
          busy={busy === "apply"}
          postgresOk={postgresOk}
          receipt={receipt}
          tokenCopied={tokenCopied}
          onCopyToken={() => {
            if (!receipt?.oneTimeToken) return;
            void navigator.clipboard.writeText(receipt.oneTimeToken).then(() => setTokenCopied(true));
          }}
        />
      </div>
    );
  }

  return (
    <div className="-m-4 flex h-[calc(100dvh-3.5rem)] min-h-0 flex-col overflow-hidden bg-background md:-m-6 md:-ml-8 md:-mr-8" data-testid="company-passport-onboarding">
      <header className="flex min-h-14 shrink-0 items-center justify-between gap-4 border-b border-[color:var(--border)] bg-background px-4 sm:px-6">
        <div className="flex min-w-0 items-center gap-3">
          <span className="flex size-7 shrink-0 items-center justify-center rounded-md border border-primary/25 text-primary">
            <Building2 className="size-3.5" strokeWidth={1.7} aria-hidden />
          </span>
          <span className="min-w-0">
            <span className="block truncate text-[12.5px] font-semibold text-foreground">Company Passport</span>
            <span className="block truncate font-mono text-[9px] uppercase tracking-[0.08em] text-[color:var(--muted-foreground)]">
              {session.mode === "assisted" ? "Assisted setup" : session.mode === "import" ? "Workspace import" : "Self-serve setup"}
            </span>
          </span>
        </div>
        <div className="flex items-center gap-3">
          <span className="hidden items-center gap-1.5 text-[10.5px] text-[color:var(--muted-foreground)] sm:flex">
            <CheckCircle2 className="size-3 text-[color:var(--nd-success)]" strokeWidth={1.7} aria-hidden />
            {savedAt ? `Saved ${savedAt}` : "Saving…"}
          </span>
          <Button asChild variant="ghost" size="sm"><Link href="/workspace/start">Exit and resume later</Link></Button>
        </div>
      </header>

      <MobileStageRail session={safeSession} onStage={(currentStage) => updateSession({ currentStage })} />

      <div className="flex min-h-0 flex-1">
        <PassportRail session={safeSession} onStage={(currentStage) => updateSession({ currentStage })} />

        <main ref={workingSheetRef} className="min-w-0 flex-1 overflow-y-auto bg-background" id="passport-working-sheet">
          <div className="mx-auto w-full max-w-[850px] px-4 py-8 sm:px-7 sm:py-10 lg:px-10">
            {error ? (
              <div className="mb-6 flex items-start gap-3 rounded-lg border border-destructive/25 bg-destructive/[0.05] p-4" role="alert">
                <AlertTriangle className="mt-0.5 size-4 shrink-0 text-destructive" strokeWidth={1.7} aria-hidden />
                <div className="min-w-0 flex-1">
                  <p className="text-[12px] font-semibold text-foreground">This step stopped safely</p>
                  <p className="mt-1 break-words text-[11px] leading-4 text-[color:var(--muted-foreground)]">{error}</p>
                </div>
                <button type="button" onClick={() => setError("")} className="flex size-8 items-center justify-center rounded-md text-[color:var(--muted-foreground)] hover:bg-[color:var(--muted)]" aria-label="Dismiss error"><X className="size-3.5" aria-hidden /></button>
              </div>
            ) : null}

            {renderStage()}

            {!receipt ? (
              <footer className="mt-10 flex flex-wrap items-center justify-between gap-4 border-t border-[color:var(--border)] pt-5">
                <Button
                  type="button"
                  variant="ghost"
                  onClick={() => updateSession({ currentStage: previousStage(session.currentStage) })}
                  disabled={currentIndex === 0}
                >
                  <ArrowLeft className="size-4" strokeWidth={1.6} aria-hidden /> Previous
                </Button>
                <div className="flex items-center gap-3">
                  <span className="hidden text-[10.5px] text-[color:var(--muted-foreground)] sm:inline"><StageStatus state={currentState} /></span>
                  {session.currentStage !== "verify" && session.currentStage !== "evidence" ? (
                    <Button type="button" onClick={goForward} disabled={!canAdvanceFrom(safeSession, session.currentStage)}>
                      Continue <ArrowRight className="size-4" strokeWidth={1.6} aria-hidden />
                    </Button>
                  ) : null}
                  {session.currentStage === "evidence" && session.draft ? (
                    <Button type="button" onClick={() => updateSession({ currentStage: "operating" })}>
                      Review operating model <ArrowRight className="size-4" strokeWidth={1.6} aria-hidden />
                    </Button>
                  ) : null}
                </div>
              </footer>
            ) : null}
          </div>
        </main>

        <PassportInspector session={safeSession} savedAt={savedAt} />
      </div>

      <p className="sr-only" aria-live="polite">{error ? `Error: ${error}` : busy === "draft" ? "Reviewing evidence" : busy === "apply" ? "Creating workspace" : savedAt ? `Passport saved at ${savedAt}` : ""}</p>
    </div>
  );
}

export const MAX_LOCAL_PATCH_BYTES = 512 * 1024;

export type LocalPatchFile = {
  id: string;
  label: string;
  patch: string;
};

export type LocalPatchStats = {
  added: number;
  removed: number;
  files: number;
};

export type ReviewFileDisposition = "text" | "binary" | "deleted";

export type ReviewFileProof = {
  path: string;
  file_lease_agent_id: string;
  disposition: ReviewFileDisposition;
  file_digest: string;
  file_lease_generation: number;
  file_lease_fence_digest: string;
  anchor_len: number;
  line_anchors: string[];
};

export type ReviewArtifact = {
  id: string;
  company_id: string;
  publication_request_id: string;
  repository_id: string;
  repository_generation: number;
  task_id: string;
  run_id: string;
  agent_id: string;
  workspace_generation: number;
  workspace_slug: string;
  backend: string;
  root_content_digest: string;
  vcs_commit_id: string;
  vcs_change_id: string | null;
  patch: string;
  patch_digest: string;
  changed_file_proof_key: string;
  files: ReviewFileProof[];
  workspace_capability_fingerprint: string;
};

export type ArtifactScope = {
  companyId: string;
  taskId: string;
  runId: string;
  artifactId: string;
};

export type ReviewRisk = "low" | "medium" | "high" | "critical";
export type ReviewFocusStatus = "todo" | "in_progress" | "reviewed" | "ignored";

export type ReviewManifestHunk = {
  id: string;
  file_id: string;
  old_start: number;
  old_count: number;
  new_start: number;
  new_count: number;
  header: string;
  physical_start_line: number;
  physical_end_line: number;
  additions: number;
  deletions: number;
  context_rows: number;
};

export type ReviewManifestFile = {
  id: string;
  old_path: string | null;
  new_path: string | null;
  display_path: string;
  status: "added" | "modified" | "deleted" | "renamed" | "binary";
  binary: boolean;
  sensitive: boolean;
  sensitive_reasons: string[];
  hunk_ids: string[];
};

export type ReviewDiffManifest = {
  schema: string;
  patch_digest: string;
  manifest_digest: string;
  files: ReviewManifestFile[];
  hunks: ReviewManifestHunk[];
  changed_rows: number;
  untrusted_patch_data: true;
};

export type ReviewEvidence = {
  id: string;
  kind: string;
  basis: "observed" | "inferred" | "missing";
  summary: string;
};

export type ReviewFocus = {
  id: string;
  title: string;
  logical_flow: string;
  explanation: string;
  reviewer_questions: string[];
  risk: ReviewRisk;
  risk_reasons: string[];
  tags: string[];
  hunk_refs: string[];
  evidence: ReviewEvidence[];
};

export type ReviewMap = {
  schema: string;
  projection_id: string;
  review_artifact_id: string;
  patch_digest: string;
  manifest_digest: string;
  summary: string;
  change_type: string;
  blast_radius: string;
  focuses: ReviewFocus[];
  coverage: {
    covered_hunks: string[];
    uncovered_hunks: string[];
    uncovered_files: string[];
  };
  evidence_basis_counts: Record<string, number>;
  authority: "intelligence_only";
};

export type ReviewFocusProgress = {
  focus_id: string;
  status: ReviewFocusStatus;
  status_reason: string | null;
  reviewed_by: string | null;
  reviewed_at: string | null;
  updated_at: string;
};

export type ReviewMapPacket = {
  review_map_id: string;
  projection_id: string;
  patch_digest: string;
  manifest_digest: string;
  map_digest: string;
  manifest: ReviewDiffManifest;
  review_map: ReviewMap;
  progress: ReviewFocusProgress[];
  created_at: string;
  proof_fresh: boolean;
  usable_for_decision_support: boolean;
  authority: "intelligence_only";
  full_diff_authoritative: true;
};

export type ReadinessDimension = {
  state: "passed" | "failed" | "pending" | "skipped" | "stale" | "missing";
  passed: number;
  failed: number;
  pending: number;
  skipped: number;
  stale: number;
  missing: number;
};

export type DecisionReadinessVector = {
  schema: string;
  artifact_proof: "fresh" | "stale";
  high_risk_focuses_reviewed: boolean;
  unreviewed_high_risk_focuses: string[];
  unresolved_blocking_findings: string[];
  rule_requirements_satisfied: boolean;
  unsatisfied_rules: string[];
  acceptance_criteria: ReadinessDimension;
  tests_and_gates: ReadinessDimension;
  traces: ReadinessDimension;
  independent_verification: string;
  rollback_evidence: string;
  sensitive_paths: string[];
  external_delivery: ReadinessDimension;
  unresolved_evidence_refs: string[];
  blocking_reasons: string[];
  no_known_blockers: boolean;
  scalar_confidence: null;
  authority: "intelligence_only";
  approval_authority: false;
  task_mutation_authority: false;
  full_diff_authoritative: true;
};

export type ReviewReadinessPacket = {
  readiness_snapshot_id: string;
  review_map_id: string;
  projection_id: string;
  patch_digest: string;
  manifest_digest: string;
  evidence_digest: string;
  rules_digest: string;
  evidence: unknown[];
  rule_requirements: unknown[];
  rule_results: unknown[];
  readiness: DecisionReadinessVector;
  created_at: string;
  proof_fresh: boolean;
  authority: "intelligence_only";
  approval_authority: false;
  task_mutation_authority: false;
  full_diff_authoritative: true;
};

export type ReadingCoordinate = {
  output_line: number;
  original_start_line: number | null;
  original_end_line: number | null;
  kind: "banner" | "source" | "omission_marker" | "elision_projection";
  file_id: string | null;
  hunk_id: string | null;
};

export type CompiledReadingDiff = {
  schema: string;
  patch_digest: string;
  manifest_digest: string;
  summary: string;
  output: string;
  coordinate_map: ReadingCoordinate[];
  retention: {
    original_changed_rows: number;
    retained_changed_rows: number;
    original_files: number;
    represented_files: number;
    original_hunks: number;
    represented_hunks: number;
    retained_changed_ratio: number;
  };
  non_applicable: true;
  full_diff_authoritative: true;
  sensitive_compression_used: boolean;
  compiler_refusals: string[];
};

export type ReadingDiffOutcome =
  | { outcome: "reading"; projection: CompiledReadingDiff }
  | { outcome: "full_diff_fallback"; patch_digest: string; refusal: string; reading_rendered: false; full_diff_authoritative: true };

export type ReadingDiffPacket = {
  reading_diff_id: string;
  projection_id: string;
  patch_digest: string;
  manifest_digest: string;
  policy_digest: string;
  compiler_protocol_version: string;
  plan_digest: string;
  outcome_digest: string;
  status: "compiled" | "refused";
  plan: unknown | null;
  outcome: ReadingDiffOutcome;
  refusal: string | null;
  latency_ms: number;
  output_tokens: number;
  gateway_receipt: { ledger: "llm_gateway_events"; provider_finished: boolean; provider_cached: boolean };
  created_at: string;
  proof_fresh: boolean;
  authority: "intelligence_only";
  full_diff_authoritative: true;
  approval_authority: false;
  task_mutation_authority: false;
};

export type ArtifactAnnotationRequest = {
  path: string;
  side: "additions";
  end_side?: "additions";
  start_line: number;
  end_line: number;
  comment: string;
  author_idempotency_key: string;
};

export type ArtifactAnnotationResult = {
  annotation: {
    id: string;
    review_artifact_id: string;
    lifecycle: "draft";
    path: string;
    file_digest: string;
    start_line: number;
    end_line: number;
    created: boolean;
    authority: "annotation_only";
  };
  governance: {
    scope: "company_os:tasks";
    principal: string;
    approval_authority: false;
    task_mutation_authority: false;
  };
};

export type ArtifactAnnotationRevisionRequest = { comment: string };

export type ArtifactAnnotationSubmissionRequest = { submission_idempotency_key: string };

export type ReviewAnnotationDelivery =
  | { state: "not_delivered" }
  | {
      state: "delivered" | "acknowledged";
      channel_id: string;
      message_id: string;
      recipient: string;
      delivered_at?: string | null;
      acknowledged_at?: string | null;
    };

export type ReviewAnnotation = {
  id: string;
  review_artifact_id: string;
  author_idempotency_key: string;
  principal: string;
  lifecycle: "draft" | "submitted";
  submitted_at?: string | null;
  path: string;
  file_digest: string;
  start_line: number;
  end_line: number;
  comment: string;
  delivery: ReviewAnnotationDelivery;
  authority: "annotation_only";
};

export type ArtifactAnnotationDeliveryRequest = {
  channel_id: string;
  recipient: string;
  delivery_idempotency_key: string;
};

export type ArtifactAnnotationDeliveryResult = {
  delivery: {
    annotation_id: string;
    message_id: string;
    recipient: string;
    delivered: boolean;
    authority: "annotation_only";
  };
  governance: {
    approval_authority: false;
    task_mutation_authority: false;
  };
};

export class ReviewArtifactRequestError extends Error {
  readonly status: number;

  constructor(message: string, status: number) {
    super(message);
    this.name = "ReviewArtifactRequestError";
    this.status = status;
  }
}

function artifactUrl(scope: ArtifactScope): string {
  return `/api/company/companies/${encodeURIComponent(scope.companyId)}/tasks/${encodeURIComponent(scope.taskId)}/runs/${encodeURIComponent(scope.runId)}/review-artifacts/${encodeURIComponent(scope.artifactId)}`;
}

async function responseJson<T>(response: Response): Promise<T> {
  // SAFETY: this helper is the single review-artifact JSON boundary; each caller supplies the endpoint-owned T and errors expose only its optional message.
  const payload = (await response.json().catch(() => null)) as (T & { error?: string }) | null;
  if (!response.ok) {
    throw new ReviewArtifactRequestError(
      payload?.error ?? `Company OS review request failed (${response.status}).`,
      response.status,
    );
  }
  if (!payload) throw new ReviewArtifactRequestError("Company OS returned an empty review response.", 502);
  return payload;
}

export async function loadReviewArtifact(scope: ArtifactScope, signal?: AbortSignal): Promise<ReviewArtifact> {
  const response = await fetch(artifactUrl(scope), {
    method: "GET",
    credentials: "same-origin",
    headers: { Accept: "application/json" },
    signal,
  });
  const payload = await responseJson<{ artifact: ReviewArtifact }>(response);
  return payload.artifact;
}

export async function loadLatestReviewMap(
  scope: ArtifactScope,
  signal?: AbortSignal,
): Promise<ReviewMapPacket | null> {
  const response = await fetch(`${artifactUrl(scope)}/intelligence/review-map`, {
    method: "GET",
    credentials: "same-origin",
    headers: { Accept: "application/json" },
    signal,
  });
  if (response.status === 404) return null;
  return responseJson<ReviewMapPacket>(response);
}

export async function loadLatestReviewReadiness(
  scope: ArtifactScope,
  signal?: AbortSignal,
): Promise<ReviewReadinessPacket | null> {
  const response = await fetch(`${artifactUrl(scope)}/intelligence/readiness`, {
    method: "GET",
    credentials: "same-origin",
    headers: { Accept: "application/json" },
    signal,
  });
  if (response.status === 404) return null;
  return responseJson<ReviewReadinessPacket>(response);
}

export async function loadLatestReadingDiff(
  scope: ArtifactScope,
  signal?: AbortSignal,
): Promise<ReadingDiffPacket | null> {
  const response = await fetch(`${artifactUrl(scope)}/intelligence/reading-diff`, {
    method: "GET",
    credentials: "same-origin",
    headers: { Accept: "application/json" },
    signal,
  });
  if (response.status === 404) return null;
  return responseJson<ReadingDiffPacket>(response);
}

export async function updateReviewFocusProgress(
  scope: ArtifactScope,
  focusId: string,
  status: ReviewFocusStatus,
  statusReason?: string,
): Promise<ReviewFocusProgress> {
  const response = await fetch(
    `${artifactUrl(scope)}/intelligence/review-map/focuses/${encodeURIComponent(focusId)}`,
    {
      method: "PATCH",
      credentials: "same-origin",
      headers: { Accept: "application/json", "Content-Type": "application/json" },
      body: JSON.stringify({ status, status_reason: statusReason?.trim() || null }),
    },
  );
  const payload = await responseJson<{ progress: ReviewFocusProgress }>(response);
  return payload.progress;
}

export async function submitReviewArtifactAnnotation(
  scope: ArtifactScope,
  request: ArtifactAnnotationRequest,
): Promise<ArtifactAnnotationResult> {
  const response = await fetch(`${artifactUrl(scope)}/annotations`, {
    method: "POST",
    credentials: "same-origin",
    headers: { Accept: "application/json", "Content-Type": "application/json" },
    body: JSON.stringify(request),
  });
  return responseJson<ArtifactAnnotationResult>(response);
}

export async function reviseReviewArtifactAnnotation(
  scope: ArtifactScope,
  annotationId: string,
  request: ArtifactAnnotationRevisionRequest,
): Promise<ReviewAnnotation> {
  const response = await fetch(`${artifactUrl(scope)}/annotations/${encodeURIComponent(annotationId)}`, {
    method: "PATCH",
    credentials: "same-origin",
    headers: { Accept: "application/json", "Content-Type": "application/json" },
    body: JSON.stringify(request),
  });
  const payload = await responseJson<{ annotation: ReviewAnnotation }>(response);
  return payload.annotation;
}

export async function submitStagedReviewArtifactAnnotation(
  scope: ArtifactScope,
  annotationId: string,
  request: ArtifactAnnotationSubmissionRequest,
): Promise<ReviewAnnotation> {
  const response = await fetch(`${artifactUrl(scope)}/annotations/${encodeURIComponent(annotationId)}/submit`, {
    method: "POST",
    credentials: "same-origin",
    headers: { Accept: "application/json", "Content-Type": "application/json" },
    body: JSON.stringify(request),
  });
  const payload = await responseJson<{ annotation: ReviewAnnotation }>(response);
  return payload.annotation;
}

export async function loadReviewArtifactAnnotations(
  scope: ArtifactScope,
  signal?: AbortSignal,
): Promise<ReviewAnnotation[]> {
  const response = await fetch(`${artifactUrl(scope)}/annotations`, {
    method: "GET",
    credentials: "same-origin",
    headers: { Accept: "application/json" },
    signal,
  });
  const payload = await responseJson<{ annotations: ReviewAnnotation[] }>(response);
  return payload.annotations;
}

export async function deliverReviewArtifactAnnotation(
  scope: ArtifactScope,
  annotationId: string,
  request: ArtifactAnnotationDeliveryRequest,
): Promise<ArtifactAnnotationDeliveryResult> {
  const response = await fetch(
    `${artifactUrl(scope)}/annotations/${encodeURIComponent(annotationId)}/delivery`,
    {
      method: "POST",
      credentials: "same-origin",
      headers: { Accept: "application/json", "Content-Type": "application/json" },
      body: JSON.stringify(request),
    },
  );
  return responseJson<ArtifactAnnotationDeliveryResult>(response);
}

export function localPatchByteLength(patch: string): number {
  return new TextEncoder().encode(patch).byteLength;
}

export function isBoundedLocalPatch(patch: string): boolean {
  return localPatchByteLength(patch) <= MAX_LOCAL_PATCH_BYTES;
}

export function isCompleteUnifiedPatch(patch: string): boolean {
  const sections = patch.split(/(?=^diff --git )/m).filter((section) => section.startsWith("diff --git "));

  return (
    sections.length > 0 &&
    sections.every(
      (section) =>
        /^--- /m.test(section) &&
        /^\+\+\+ /m.test(section) &&
        /^@@ -\d+(?:,\d+)? \+\d+(?:,\d+)? @@/m.test(section),
    )
  );
}

export function splitUnifiedPatchFiles(patch: string): LocalPatchFile[] {
  if (!isCompleteUnifiedPatch(patch)) return [];

  return patch
    .split(/(?=^diff --git )/m)
    .filter((section) => section.startsWith("diff --git "))
    .map((section, index) => {
      const gitHeader = section.match(/^diff --git a\/(.+?) b\/(.+)$/m);
      const additionHeader = section.match(/^\+\+\+ b\/(.+)$/m);
      const label = additionHeader?.[1] ?? gitHeader?.[2] ?? gitHeader?.[1] ?? `Changed file ${index + 1}`;

      return {
        id: `${index}:${label}`,
        label,
        patch: section,
      };
    });
}

/** Extract individually renderable text hunks from an artifact that may also
 * contain binary or deleted file sections. Non-renderable files remain visible
 * through their broker proof and disposition in the review panel. */
export function splitReviewArtifactPatchFiles(patch: string): LocalPatchFile[] {
  return patch
    .split(/(?=^diff --git )/m)
    .filter((section) => section.startsWith("diff --git ") && isCompleteUnifiedPatch(section))
    .map((section, index) => {
      const gitHeader = section.match(/^diff --git a\/(.+?) b\/(.+)$/m);
      const additionHeader = section.match(/^\+\+\+ b\/(.+)$/m);
      const label = additionHeader?.[1] ?? gitHeader?.[2] ?? gitHeader?.[1] ?? `Changed file ${index + 1}`;
      return { id: `${index}:${label}`, label, patch: section };
    });
}

export function getLocalPatchStats(patch: string): LocalPatchStats {
  if (!isCompleteUnifiedPatch(patch)) {
    return { added: 0, removed: 0, files: 0 };
  }

  const lines = patch.split("\n");

  return {
    added: lines.filter((line) => line.startsWith("+") && !line.startsWith("+++ ")).length,
    removed: lines.filter((line) => line.startsWith("-") && !line.startsWith("--- ")).length,
    files: splitUnifiedPatchFiles(patch).length,
  };
}

const RISK_ORDER = { critical: 0, high: 1, medium: 2, low: 3 } satisfies Record<ReviewRisk, number>;

export function riskOrderedFocuses(focuses: ReviewFocus[]): ReviewFocus[] {
  return [...focuses].sort(
    (left, right) => RISK_ORDER[left.risk] - RISK_ORDER[right.risk] || left.id.localeCompare(right.id),
  );
}

/** Build an exact, structurally valid projection from manifest-owned physical
 * lines. The model never supplies coordinates and the original patch remains
 * available as the authoritative Full view. */
export function buildFocusedPatch(
  patch: string,
  manifest: ReviewDiffManifest,
  focus: Pick<ReviewFocus, "hunk_refs">,
): string {
  const selected = new Set(focus.hunk_refs);
  const hunks = manifest.hunks
    .filter((hunk) => selected.has(hunk.id))
    .sort((left, right) => left.physical_start_line - right.physical_start_line);
  if (hunks.length !== selected.size || hunks.length === 0) return "";
  const lines = patch.split("\n");
  const fileById = new Map(manifest.files.map((file) => [file.id, file]));
  const grouped = new Map<string, ReviewManifestHunk[]>();
  for (const hunk of hunks) grouped.set(hunk.file_id, [...(grouped.get(hunk.file_id) ?? []), hunk]);
  const sections: string[] = [];
  for (const fileHunks of grouped.values()) {
    const first = fileHunks[0];
    if (!fileById.has(first.file_id)) return "";
    let headerStart = first.physical_start_line - 2;
    while (headerStart >= 0 && !lines[headerStart]?.startsWith("diff --git ")) headerStart -= 1;
    if (headerStart < 0) return "";
    const firstHunkIndex = first.physical_start_line - 1;
    const output = lines.slice(headerStart, firstHunkIndex);
    for (const hunk of fileHunks) {
      output.push(...lines.slice(hunk.physical_start_line - 1, hunk.physical_end_line));
    }
    sections.push(output.join("\n"));
  }
  const focused = `${sections.join("\n")}\n`;
  return isCompleteUnifiedPatch(focused) ? focused : "";
}

export function filePathAtPhysicalDiffLine(patch: string, physicalLine: number): string | null {
  if (!Number.isInteger(physicalLine) || physicalLine < 1) return null;
  const lines = patch.split("\n");
  if (physicalLine > lines.length) return null;
  for (let index = physicalLine - 1; index >= 0; index -= 1) {
    const match = lines[index].match(/^diff --git a\/(.+?) b\/(.+)$/);
    if (match) return match[2] ?? match[1] ?? null;
  }
  return null;
}

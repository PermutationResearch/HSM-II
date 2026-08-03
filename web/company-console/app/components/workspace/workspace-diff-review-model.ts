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

export type ArtifactAnnotationRequest = {
  path: string;
  side: "additions";
  end_side?: "additions";
  start_line: number;
  end_line: number;
  comment: string;
  author_idempotency_key: string;
  submission_idempotency_key: string;
};

export type ArtifactAnnotationResult = {
  annotation: {
    id: string;
    review_artifact_id: string;
    lifecycle: "submitted";
    path: string;
    file_digest: string;
    start_line: number;
    end_line: number;
    created: boolean;
    transitioned: boolean;
    authority: "annotation_only";
  };
  governance: {
    scope: "company_os:tasks";
    principal: string;
    approval_authority: false;
    task_mutation_authority: false;
  };
};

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

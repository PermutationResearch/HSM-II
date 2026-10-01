"use client";

import { useMutation } from "@tanstack/react-query";

import { isNumberValue, isRecordValue, isStringValue, type JsonObject, type JsonValue } from "@/app/lib/json-value";

type ApiMutationResponse = {
  error?: string;
  promoted?: number;
  imported?: number;
  candidate_id?: string;
  evidence_state?: string;
};

async function readMutationResponse(response: Response): Promise<ApiMutationResponse> {
  const raw: JsonValue = await response.json().catch(() => ({}));
  const value = isRecordValue(raw) ? raw : {};
  return {
    error: isStringValue(value.error) ? value.error : undefined,
    promoted: isNumberValue(value.promoted) ? value.promoted : undefined,
    imported: isNumberValue(value.imported) ? value.imported : undefined,
    candidate_id: isStringValue(value.candidate_id) ? value.candidate_id : undefined,
    evidence_state: isStringValue(value.evidence_state) ? value.evidence_state : undefined,
  };
}

async function checkedMutation(response: Response): Promise<ApiMutationResponse> {
  const result = await readMutationResponse(response);
  if (!response.ok) throw new Error(result.error ?? `${response.status}`);
  return result;
}

type MutationScope = { apiBase: string; companyId: string | null; onSuccess: () => void };

export function useIntelligenceGoalMutation({ apiBase, companyId, onSuccess }: MutationScope) {
  return useMutation({
    mutationFn: async (title: string) => checkedMutation(await fetch(`${apiBase}/api/company/companies/${companyId}/goals`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ title: title.trim() }),
    })),
    onSuccess,
  });
}

export function useIntelligenceImprovementMutations({ apiBase, companyId, onSuccess }: MutationScope) {
  const generateProposals = useMutation({
    mutationFn: async () => checkedMutation(await fetch(`${apiBase}/api/company/companies/${companyId}/self-improvement/proposals/generate?limit=24`, { method: "POST" })),
    onSuccess,
  });
  const runWeeklyNudge = useMutation({
    mutationFn: async () => checkedMutation(await fetch(`${apiBase}/api/company/self-improvement/weekly-nudge`, { method: "POST" })),
    onSuccess,
  });
  const replayProposal = useMutation({
    mutationFn: async (proposalId: string) => checkedMutation(await fetch(`${apiBase}/api/company/companies/${companyId}/self-improvement/proposals/${proposalId}/replay`, { method: "POST" })),
    onSuccess,
  });
  const applyProposal = useMutation({
    mutationFn: async (proposalId: string) => checkedMutation(await fetch(`${apiBase}/api/company/companies/${companyId}/self-improvement/proposals/${proposalId}/apply`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ approved_by: "operator-ui" }),
    })),
    onSuccess,
  });
  return { generateProposals, runWeeklyNudge, replayProposal, applyProposal };
}

type PromotionMutationScope = {
  apiBase: string;
  companyId: string | null;
  onPromoteSuccess: () => void;
  onImportSuccess: () => void;
  onRollbackSuccess: () => void;
};

export function useIntelligencePromotionMutations({
  apiBase,
  companyId,
  onPromoteSuccess,
  onImportSuccess,
  onRollbackSuccess,
}: PromotionMutationScope) {
  const promoteRoodb = useMutation({
    mutationFn: async (skills: unknown[]) => checkedMutation(await fetch(`${apiBase}/api/company/companies/${companyId}/promote/roodb-skills`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ skills, promoted_by: "operator-ui" }),
    })),
    onSuccess: onPromoteSuccess,
  });
  const importLadybug = useMutation({
    mutationFn: async (beliefs: unknown[]) => checkedMutation(await fetch(`${apiBase}/api/company/companies/${companyId}/promote/ladybug-bundle`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ beliefs, promoted_by: "operator-ui" }),
    })),
    onSuccess: onImportSuccess,
  });
  const rollbackPromotion = useMutation({
    mutationFn: async (promotionId: string) => checkedMutation(await fetch(`${apiBase}/api/company/companies/${companyId}/promote/rollback/${promotionId}`, { method: "POST" })),
    onSuccess: onRollbackSuccess,
  });
  return { promoteRoodb, importLadybug, rollbackPromotion };
}

type IngestRequest = { endpoint: "web" | "file" | "image" | "audio"; body: JsonObject };
type MemoryUpdateRequest = { memoryId: string; title?: string; body?: string };

type MemoryMutationScope = {
  apiBase: string;
  companyId: string | null;
  onIngestSuccess: () => void;
  onRetrySuccess: () => void;
  onUpdateSuccess: () => void;
};

export function useIntelligenceMemoryMutations({
  apiBase,
  companyId,
  onIngestSuccess,
  onRetrySuccess,
  onUpdateSuccess,
}: MemoryMutationScope) {
  const ingestMemory = useMutation({
    mutationFn: async ({ endpoint, body }: IngestRequest) => checkedMutation(await fetch(`${apiBase}/api/company/companies/${companyId}/memory/ingest/${endpoint}`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    })),
    onSuccess: onIngestSuccess,
  });
  const retryArtifact = useMutation({
    mutationFn: async (artifactId: string) => checkedMutation(await fetch(`${apiBase}/api/company/companies/${companyId}/memory/artifacts/${artifactId}/retry`, { method: "POST" })),
    onSuccess: onRetrySuccess,
  });
  const updateMemory = useMutation({
    mutationFn: async ({ memoryId, title, body }: MemoryUpdateRequest) =>
      checkedMutation(await fetch(`${apiBase}/api/company/companies/${companyId}/memory/${encodeURIComponent(memoryId)}`, {
        method: "PATCH",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ title, body }),
      })),
    onSuccess: onUpdateSuccess,
  });
  return { ingestMemory, retryArtifact, updateMemory };
}

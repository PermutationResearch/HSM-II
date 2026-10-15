import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { readRollbackBinding, rollbackSubmission, type RuntimePolicyRollbackBinding } from "./runtime-policy-rollback";
import { companyOsUrl } from "./company-api-url";
import { getErrorMessage, readJsonObject } from "./hsm-query-utils";
import { isRecordValue, isStringValue, type JsonObject, type JsonValue } from "./json-value";

export const PROMPT_LAYER_KINDS = [
  "company",
  "agent",
  "work_mode",
  "role",
  "task",
  "experiment",
] as const;

export type PromptLayerKind = (typeof PROMPT_LAYER_KINDS)[number];
export type GovernedPromptLayer = { kind: PromptLayerKind; version: string; content: string };

export type RuntimePolicyPromptDelta = {
  id: string;
  title: string;
  rationale: string;
  source: string;
  status: string;
  proposedBy?: string;
  verifier?: string;
  reviewedBy?: string;
  createdAt?: string;
  candidateDigest?: string;
  layers: GovernedPromptLayer[];
};

export type RuntimePolicyPromptProjection = {
  activePolicy: JsonObject;
  activePolicyDigest: string;
  activeVersion?: string;
  rollbackBinding?: RuntimePolicyRollbackBinding;
  activeLayers: GovernedPromptLayer[];
  proposals: RuntimePolicyPromptDelta[];
};

function asObject(value: JsonValue | undefined): JsonObject | null {
  return isRecordValue(value) ? value : null;
}

function isPromptLayerKind<T>(value: T): value is T & PromptLayerKind {
  return isStringValue(value) && PROMPT_LAYER_KINDS.some((allowed) => allowed === value);
}

function parseLayers(value: JsonValue | undefined): GovernedPromptLayer[] {
  const program = asObject(value);
  if (program?.schema !== "hsm.company_os.prompt_program.v1" || !Array.isArray(program.layers)) return [];
  const seen = new Set<string>();
  const layers: GovernedPromptLayer[] = [];
  for (const candidate of program.layers) {
    const layer = asObject(candidate);
    const kind = layer?.kind;
    const version = isStringValue(layer?.version) ? layer.version : "";
    const content = isStringValue(layer?.content) ? layer.content : "";
    if (!isPromptLayerKind(kind) || seen.has(kind) || !version || !content) {
      return [];
    }
    seen.add(kind);
    layers.push({ kind, version, content });
  }
  return layers.sort(
    (left, right) => PROMPT_LAYER_KINDS.indexOf(left.kind) - PROMPT_LAYER_KINDS.indexOf(right.kind),
  );
}

function parseDelta(value: JsonValue): RuntimePolicyPromptDelta | null {
  const row = asObject(value);
  const delta = asObject(row?.delta);
  if (!row || !delta || !("prompt_program" in delta)) return null;
  const layers = parseLayers(delta.prompt_program);
  if (!layers.length) return null;
  const id = row.id;
  const title = row.title;
  const rationale = row.rationale;
  const source = row.source;
  const status = row.status;
  if (!isStringValue(id) || !isStringValue(title) || !isStringValue(rationale)
    || !isStringValue(source) || !isStringValue(status)) return null;
  return {
    id,
    title,
    rationale,
    source,
    status,
    proposedBy: isStringValue(row.proposed_by) ? row.proposed_by : undefined,
    verifier: isStringValue(row.verifier) ? row.verifier : undefined,
    reviewedBy: isStringValue(row.reviewed_by) ? row.reviewed_by : undefined,
    createdAt: isStringValue(row.created_at) ? row.created_at : undefined,
    candidateDigest: isStringValue(row.candidate_digest) ? row.candidate_digest : undefined,
    layers,
  };
}

const queryKey = (apiBase: string, companyId: string | null) =>
  ["hsm", "runtime-policy-prompts", apiBase, companyId] as const;

export function useRuntimePolicyPrompts(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: queryKey(apiBase, companyId),
    enabled: !!companyId,
    queryFn: async (): Promise<RuntimePolicyPromptProjection> => {
      const base = companyOsUrl(apiBase, `/api/company/companies/${companyId}/runtime-policy`);
      const [activeResponse, deltasResponse] = await Promise.all([
        fetch(`${base}/active`),
        fetch(`${base}/deltas?limit=200`),
      ]);
      const activeBody = await readJsonObject(activeResponse);
      const deltasBody = await readJsonObject(deltasResponse);
      if (!activeResponse.ok) throw new Error(getErrorMessage(activeBody, `active runtime policy ${activeResponse.status}`));
      if (!deltasResponse.ok) throw new Error(getErrorMessage(deltasBody, `runtime policy deltas ${deltasResponse.status}`));
      const activeRow = asObject(activeBody.active_runtime_policy);
      const activePolicy = asObject(activeRow?.policy) ?? {};
      const digest = activeBody.active_runtime_policy_digest;
      if (!isStringValue(digest)) throw new Error("active runtime policy response has no digest");
      const proposals = Array.isArray(deltasBody.runtime_policy_deltas)
        ? deltasBody.runtime_policy_deltas.map(parseDelta).filter((row): row is RuntimePolicyPromptDelta => row !== null)
        : [];
      return {
        activePolicy,
        rollbackBinding: readRollbackBinding(activeBody.rollback_binding),
        activePolicyDigest: digest,
        activeVersion: isStringValue(activeRow?.version) ? activeRow.version : undefined,
        activeLayers: parseLayers(activePolicy.prompt_program),
        proposals,
      };
    },
    refetchInterval: 20_000,
  });
}

export function useProposeRuntimePolicyPrompt(apiBase: string, companyId: string) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: async (input: {
      title: string;
      rationale: string;
      layers: GovernedPromptLayer[];
      activePolicy: JsonObject;
      activePolicyDigest: string;
    }) => {
      const candidate: JsonObject = { ...input.activePolicy };
      delete candidate.prompt_addendum;
      candidate.prompt_program = {
        schema: "hsm.company_os.prompt_program.v1",
        layers: input.layers,
      };
      const response = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/runtime-policy/deltas`),
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            source: "company_console_prompt_editor",
            title: input.title,
            rationale: input.rationale,
            delta: candidate,
            evidence: {
              schema: "hsm.company_os.prompt_program_proposal_evidence.v1",
              base_policy_digest: input.activePolicyDigest,
            },
            expected_active_policy_digest: input.activePolicyDigest,
          }),
        },
      );
      const body = await readJsonObject(response);
      if (!response.ok) throw new Error(getErrorMessage(body, `propose prompt policy ${response.status}`));
      return body;
    },
    onSuccess: () => void client.invalidateQueries({ queryKey: queryKey(apiBase, companyId) }),
  });
}

export function useVerifyRuntimePolicyPrompt(apiBase: string, companyId: string) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: async (deltaId: string) => {
      const response = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/runtime-policy/deltas/${deltaId}/verify`), {
        method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({}),
      });
      const body = await readJsonObject(response);
      if (!response.ok) throw new Error(getErrorMessage(body, `verify prompt policy ${response.status}`));
      return body;
    },
    onSuccess: () => void client.invalidateQueries({ queryKey: queryKey(apiBase, companyId) }),
  });
}

export function useReviewRuntimePolicyPrompt(apiBase: string, companyId: string) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: async ({ deltaId, decision }: { deltaId: string; decision: "approve" | "reject" }) => {
      const response = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/runtime-policy/deltas/${deltaId}/review`), {
        method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ decision }),
      });
      const body = await readJsonObject(response);
      if (!response.ok) throw new Error(getErrorMessage(body, `review prompt policy ${response.status}`));
      return body;
    },
    onSuccess: () => void client.invalidateQueries({ queryKey: queryKey(apiBase, companyId) }),
  });
}

export function useRollbackRuntimePolicy(apiBase: string, companyId: string) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: async (input: { binding: RuntimePolicyRollbackBinding; reason: string }) => {
      const response = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/runtime-policy/versions/${input.binding.version_id}/rollback`), {
        method: "POST", headers: { "Content-Type": "application/json" },
        body: JSON.stringify(rollbackSubmission(input.binding, input.reason)),
      });
      const body = await readJsonObject(response);
      if (!response.ok) throw new Error(getErrorMessage(body, `restore policy ${response.status}`));
      return body;
    },
    onSuccess: () => void client.invalidateQueries({ queryKey: queryKey(apiBase, companyId) }),
  });
}

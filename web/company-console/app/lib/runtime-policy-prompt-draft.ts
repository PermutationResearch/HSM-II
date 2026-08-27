import type { JsonObject } from "./json-value";
import type {
  GovernedPromptLayer,
  RuntimePolicyPromptProjection,
} from "./runtime-policy-prompts";

export type RuntimePolicyPromptDraft = {
  activePolicy: JsonObject;
  activePolicyDigest: string;
  layers: GovernedPromptLayer[];
};

function cloneJsonObject(value: JsonObject): JsonObject {
  return structuredClone(value);
}

function cloneLayers(layers: GovernedPromptLayer[]): GovernedPromptLayer[] {
  return layers.map((layer) => ({ ...layer }));
}

/** Capture the exact policy head once. Refresh polling may update the inbox,
 * but it cannot silently rebase a draft after the operator starts editing.
 */
export function beginPromptDraft(
  projection: Pick<
    RuntimePolicyPromptProjection,
    "activePolicy" | "activePolicyDigest" | "activeLayers"
  >,
  existing?: RuntimePolicyPromptDraft | null,
): RuntimePolicyPromptDraft {
  if (existing) return existing;
  return {
    activePolicy: cloneJsonObject(projection.activePolicy),
    activePolicyDigest: projection.activePolicyDigest,
    layers: cloneLayers(projection.activeLayers),
  };
}

export function promptDraftSubmission(
  draft: RuntimePolicyPromptDraft,
  layers: GovernedPromptLayer[],
): RuntimePolicyPromptDraft {
  return {
    activePolicy: cloneJsonObject(draft.activePolicy),
    activePolicyDigest: draft.activePolicyDigest,
    layers: cloneLayers(layers),
  };
}

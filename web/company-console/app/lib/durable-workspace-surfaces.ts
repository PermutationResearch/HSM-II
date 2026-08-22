import type { JsonObject, JsonValue } from "@/app/lib/json-value";

export const TASK_MUTATION_SCOPE = "company_os:tasks";

export type RoutineDraft = {
  name: string;
  trigger: string;
  action: string;
  schedule: string;
  coalesceKey: string;
  templateId: string;
  outputContract: string;
  binding: { scope: string; providerKey: string; envVar: string };
};

export type CompanyRoutine = {
  id: string;
  slug: string;
  name: string;
  description: string;
  schedule: JsonObject;
  trigger_config: JsonObject;
  env: JsonObject;
  secrets: JsonObject;
  coalescing: JsonObject;
  actions: JsonValue[];
  status: string;
  created_at: string;
  updated_at: string;
};

export type CompanyRoutineRun = {
  id: string;
  routine_id: string;
  status: string;
  coalescing_key?: string | null;
  started_at?: string | null;
  finished_at?: string | null;
  created_at: string;
};

function routineSlug(name: string): string {
  const slug = name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return slug || "routine";
}

export function buildRoutinePayload(draft: RoutineDraft) {
  const env = draft.binding.envVar
    ? { [draft.binding.envVar]: { credentialProviderKey: draft.binding.providerKey } }
    : {};
  return {
    slug: routineSlug(draft.name),
    name: draft.name.trim(),
    description: `Agent-loop routine ${draft.templateId}`,
    schedule: { expression: draft.schedule },
    triggerConfig: { kind: draft.trigger },
    env,
    secrets: {
      scope: draft.binding.scope,
      providerKey: draft.binding.providerKey,
      envVar: draft.binding.envVar,
    },
    coalescing: { key: draft.coalesceKey },
    actions: [{ type: draft.action, outputContract: draft.outputContract }],
  };
}

export function buildNotificationSubscriptionPayload(input: {
  provider: "slack" | "discord";
  target: string;
  event: string;
}) {
  return {
    connector_key: input.provider,
    provider_key: input.provider,
    event_type: input.event,
    trigger_kind: "manual",
    action_type: "send_notification",
    action_payload: { target: input.target.trim() },
  };
}

type ProtectedAssignmentDelegation = {
  grantee: string;
  action_scope: string;
  status: string;
  effective: boolean;
};

export function taskAuthorityDecision(
  delegations: ProtectedAssignmentDelegation[],
  principal: string,
): "allowed" | "requires_human" {
  const candidate = principal.trim();
  return delegations.some(
    (delegation) =>
      delegation.grantee === candidate &&
      delegation.action_scope === TASK_MUTATION_SCOPE &&
      delegation.status === "active" &&
      delegation.effective,
  )
    ? "allowed"
    : "requires_human";
}

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { companyOsUrl } from "./company-api-url";
import { getErrorMessage, readJsonObject } from "./hsm-query-utils";
import {
  isNumberValue,
  isRecordValue,
  isStringValue,
  type JsonObject,
  type JsonValue,
} from "./json-value";

/** What a definition may touch, including everything it calls. */
export type WorldEffect = "pure" | "reads_state" | "writes_state";

export type WorldIssue = { code: string; message: string };

export type WorldExampleResult = {
  index: number;
  ok: boolean;
  value?: JsonValue;
  mismatch?: string;
  errorMessage?: string;
};

export type WorldCheckReport = {
  ok: boolean;
  effect: WorldEffect;
  issues: WorldIssue[];
  examples: WorldExampleResult[];
  regressions: Array<{ definition: string; example: WorldExampleResult }>;
  dependents: string[];
  replacesExisting: boolean;
};

export type WorldDefinition = {
  name: string;
  doc: string;
  params: string[];
  restParam?: string;
  effect: WorldEffect;
  calls: string[];
  calledBy: string[];
  versionId: string;
  version: number;
  source: string;
  examples: JsonValue[];
};

export type WorldVersionStatus = "pending_review" | "failed_checks" | "accepted" | "rejected";

export type WorldVersion = {
  id: string;
  name: string;
  version: number;
  source: string;
  examples: JsonValue[];
  doc: string;
  effect: WorldEffect;
  checkReport: WorldCheckReport;
  checksPassed: boolean;
  status: WorldVersionStatus;
  intent: string;
  repairsVersionId?: string;
  proposedBy: string;
  proposedByKind: "agent" | "human";
  proposedAt: string;
  decidedBy?: string;
  decidedAt?: string;
  decisionNote?: string;
};

export type WorldEvent = {
  id: string;
  kind: string;
  name: string;
  versionId?: string;
  actor: string;
  actorKind: string;
  payload: JsonObject;
  createdAt: string;
};

export type WorldStateEntry = { key: string; value: JsonValue; revision: number; updatedBy: string; updatedAt: string };

export type WorldOverview = {
  definitions: WorldDefinition[];
  pendingReview: number;
  retired: number;
  stateKeys: number;
  stateBytes: number;
  stateMaxBytes: number;
};

export type WorldCallOutcome = {
  ok: boolean;
  value?: JsonValue;
  errorKind?: string;
  errorMessage?: string;
  errorStack: string[];
  writes: Array<{ key: string; deleted: boolean }>;
  fuelUsed: number;
  effect: WorldEffect;
  eventId?: string;
};

function asObject(value: JsonValue | undefined): JsonObject | null {
  return isRecordValue(value) ? value : null;
}

function text(value: JsonValue | undefined, fallback = ""): string {
  return isStringValue(value) ? value : fallback;
}

function optionalText(value: JsonValue | undefined): string | undefined {
  return isStringValue(value) && value !== "" ? value : undefined;
}

function strings(value: JsonValue | undefined): string[] {
  return Array.isArray(value) ? value.filter(isStringValue) : [];
}

function count(value: JsonValue | undefined): number {
  return isNumberValue(value) ? value : 0;
}

export function parseEffect(value: JsonValue | undefined): WorldEffect {
  return value === "reads_state" || value === "writes_state" ? value : "pure";
}

/** Plain words for an effect, as a person deciding on it reads it. */
export function effectLabel(effect: WorldEffect): string {
  switch (effect) {
    case "writes_state":
      return "Changes saved data";
    case "reads_state":
      return "Reads saved data";
    default:
      return "Computes only";
  }
}

function parseExampleResult(value: JsonValue): WorldExampleResult | null {
  const row = asObject(value);
  if (!row || !isNumberValue(row.index)) return null;
  const error = asObject(row.error);
  return {
    index: row.index,
    ok: row.ok === true,
    value: row.value,
    mismatch: optionalText(row.mismatch),
    errorMessage: error ? text(error.message) : undefined,
  };
}

export function parseCheckReport(value: JsonValue | undefined): WorldCheckReport {
  const row = asObject(value) ?? {};
  const issues = Array.isArray(row.issues)
    ? row.issues.flatMap((issue) => {
        const item = asObject(issue);
        return item && isStringValue(item.message) ? [{ code: text(item.code), message: item.message }] : [];
      })
    : [];
  const examples = Array.isArray(row.examples)
    ? row.examples.map(parseExampleResult).filter((item): item is WorldExampleResult => item !== null)
    : [];
  const regressions = Array.isArray(row.regressions)
    ? row.regressions.flatMap((regression) => {
        const item = asObject(regression);
        const example = item ? parseExampleResult(item.example ?? null) : null;
        return item && example ? [{ definition: text(item.definition), example }] : [];
      })
    : [];
  return {
    ok: row.ok === true,
    effect: parseEffect(row.effect),
    issues,
    examples,
    regressions,
    dependents: strings(row.dependents),
    replacesExisting: row.replaces_existing === true,
  };
}

export function parseWorldDefinition(value: JsonValue): WorldDefinition | null {
  const row = asObject(value);
  if (!row || !isStringValue(row.name) || !isStringValue(row.version_id)) return null;
  return {
    name: row.name,
    doc: text(row.doc),
    params: strings(row.params),
    restParam: optionalText(row.rest_param),
    effect: parseEffect(row.effect),
    calls: strings(row.calls),
    calledBy: strings(row.called_by),
    versionId: row.version_id,
    version: count(row.version),
    source: text(row.source),
    examples: Array.isArray(row.examples) ? row.examples : [],
  };
}

function parseStatus(value: JsonValue | undefined): WorldVersionStatus | null {
  return value === "pending_review" || value === "failed_checks" || value === "accepted" || value === "rejected"
    ? value
    : null;
}

export function parseWorldVersion(value: JsonValue): WorldVersion | null {
  const row = asObject(value);
  const status = parseStatus(row?.status);
  if (!row || !status || !isStringValue(row.id) || !isStringValue(row.name)) return null;
  return {
    id: row.id,
    name: row.name,
    version: count(row.version),
    source: text(row.source),
    examples: Array.isArray(row.examples) ? row.examples : [],
    doc: text(row.doc),
    effect: parseEffect(row.effect),
    checkReport: parseCheckReport(row.check_report),
    checksPassed: row.checks_passed === true,
    status,
    intent: text(row.intent),
    repairsVersionId: optionalText(row.repairs_version_id),
    proposedBy: text(row.proposed_by),
    proposedByKind: row.proposed_by_kind === "human" ? "human" : "agent",
    proposedAt: text(row.proposed_at),
    decidedBy: optionalText(row.decided_by),
    decidedAt: optionalText(row.decided_at),
    decisionNote: optionalText(row.decision_note),
  };
}

export function parseWorldEvent(value: JsonValue): WorldEvent | null {
  const row = asObject(value);
  if (!row || !isStringValue(row.id) || !isStringValue(row.kind)) return null;
  return {
    id: row.id,
    kind: row.kind,
    name: text(row.name),
    versionId: optionalText(row.version_id),
    actor: text(row.actor),
    actorKind: text(row.actor_kind),
    payload: asObject(row.payload) ?? {},
    createdAt: text(row.created_at),
  };
}

export function parseWorldOverview(body: JsonObject): WorldOverview {
  const state = asObject(body.state) ?? {};
  return {
    definitions: Array.isArray(body.definitions)
      ? body.definitions.map(parseWorldDefinition).filter((row): row is WorldDefinition => row !== null)
      : [],
    pendingReview: count(body.pending_review),
    retired: count(body.retired),
    stateKeys: count(state.keys),
    stateBytes: count(state.bytes),
    stateMaxBytes: count(state.max_bytes),
  };
}

export function parseCallOutcome(body: JsonObject): WorldCallOutcome {
  const outcome = asObject(body.outcome) ?? {};
  const error = asObject(outcome.error);
  const writes = Array.isArray(outcome.writes)
    ? outcome.writes.flatMap((write) => {
        const item = asObject(write);
        return item && isStringValue(item.key) ? [{ key: item.key, deleted: item.value === null }] : [];
      })
    : [];
  return {
    ok: outcome.ok === true,
    value: outcome.value,
    errorKind: error ? text(error.kind) : undefined,
    errorMessage: error ? text(error.message) : undefined,
    errorStack: error ? strings(error.stack) : [],
    writes,
    fuelUsed: count(outcome.fuel_used),
    effect: parseEffect(outcome.effect),
    eventId: optionalText(body.event_id),
  };
}

/**
 * Reads call arguments typed by a person: a JSON array (`[2, "x"]`), or empty
 * for none. Anything else is refused with a reason rather than guessed at.
 */
export function parseArgsText(input: string): { ok: true; args: JsonValue[] } | { ok: false; error: string } {
  const trimmed = input.trim();
  if (!trimmed) return { ok: true, args: [] };
  let parsed: JsonValue;
  try {
    parsed = JSON.parse(trimmed);
  } catch (error) {
    return { ok: false, error: `Arguments must be JSON: ${error instanceof Error ? error.message : String(error)}` };
  }
  if (!Array.isArray(parsed)) {
    return { ok: false, error: "Arguments are a JSON list, one entry per parameter, e.g. [2, \"north\"]" };
  }
  return { ok: true, args: parsed };
}

/** The task a world request created, from the request response. */
export function requestedTaskId(body: JsonObject): string | null {
  const task = asObject(body.task);
  return task && isStringValue(task.id) ? task.id : null;
}

/** Plain words for a ledger event kind. */
export function worldEventLabel(kind: string): string {
  switch (kind) {
    case "requested":
      return "asked for";
    case "proposed":
      return "proposed";
    case "accepted":
      return "accepted";
    case "rejected":
      return "rejected";
    case "rolled_back":
      return "went back on";
    case "retired":
      return "retired";
    case "called":
      return "ran";
    case "call_failed":
      return "ran (failed)";
    default:
      return kind;
  }
}

/** The request an agent receives when a person asks it to repair a failed call. */
export function repairRequestText(name: string, outcome: WorldCallOutcome, args: JsonValue[]): string {
  return [
    `Repair the world definition \`${name}\`.`,
    `Calling it with args ${JSON.stringify(args)} failed: ${outcome.errorMessage ?? "unknown error"}`
      + (outcome.errorKind ? ` (${outcome.errorKind} error)` : "")
      + (outcome.errorStack.length ? ` in ${outcome.errorStack.join(" <- ")}` : "")
      + ".",
    outcome.eventId
      ? `Use company_world_repair with failed_event_id ${outcome.eventId}, and keep the failing args as an example with the correct result.`
      : "Propose a corrected definition with an example that reproduces this call.",
  ].join("\n");
}

const worldKey = (apiBase: string, companyId: string | null) => ["hsm", "living-world", apiBase, companyId] as const;

function worldUrl(apiBase: string, companyId: string, suffix = ""): string {
  return companyOsUrl(apiBase, `/api/company/companies/${companyId}/world${suffix}`);
}

async function getJson(url: string, what: string): Promise<JsonObject> {
  const response = await fetch(url);
  const body = await readJsonObject(response);
  if (!response.ok) throw new Error(getErrorMessage(body, `${what} ${response.status}`));
  return body;
}

/** A refused world mutation; `body` keeps a returned check report for display. */
export class WorldRequestError extends Error {
  readonly body: JsonObject;
  readonly status: number;
  constructor(message: string, status: number, body: JsonObject) {
    super(message);
    this.name = "WorldRequestError";
    this.status = status;
    this.body = body;
  }
}

async function postJson(url: string, body: JsonObject, what: string): Promise<JsonObject> {
  const response = await fetch(url, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  const json = await readJsonObject(response);
  if (!response.ok) throw new WorldRequestError(getErrorMessage(json, `${what} ${response.status}`), response.status, json);
  return json;
}

export function useWorldOverview(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: [...worldKey(apiBase, companyId), "overview"],
    enabled: !!companyId,
    queryFn: async () => parseWorldOverview(await getJson(worldUrl(apiBase, companyId ?? ""), "world")),
    refetchInterval: 15_000,
  });
}

export function useWorldVersions(apiBase: string, companyId: string | null, filter: { status?: WorldVersionStatus; name?: string }) {
  return useQuery({
    queryKey: [...worldKey(apiBase, companyId), "versions", filter.status ?? "", filter.name ?? ""],
    enabled: !!companyId,
    queryFn: async () => {
      const params = new URLSearchParams({ limit: "200" });
      if (filter.status) params.set("status", filter.status);
      if (filter.name) params.set("name", filter.name);
      const body = await getJson(worldUrl(apiBase, companyId ?? "", `/definitions?${params}`), "world definitions");
      return Array.isArray(body.versions)
        ? body.versions.map(parseWorldVersion).filter((row): row is WorldVersion => row !== null)
        : [];
    },
    refetchInterval: 15_000,
  });
}

export function useWorldEvents(apiBase: string, companyId: string | null, name?: string) {
  return useQuery({
    queryKey: [...worldKey(apiBase, companyId), "events", name ?? ""],
    enabled: !!companyId,
    queryFn: async () => {
      const params = new URLSearchParams({ limit: "100" });
      if (name) params.set("name", name);
      const body = await getJson(worldUrl(apiBase, companyId ?? "", `/events?${params}`), "world events");
      return Array.isArray(body.events)
        ? body.events.map(parseWorldEvent).filter((row): row is WorldEvent => row !== null)
        : [];
    },
    refetchInterval: 15_000,
  });
}

export function useWorldState(apiBase: string, companyId: string | null, prefix: string) {
  return useQuery({
    queryKey: [...worldKey(apiBase, companyId), "state", prefix],
    enabled: !!companyId,
    queryFn: async (): Promise<WorldStateEntry[]> => {
      const params = new URLSearchParams({ prefix, limit: "500" });
      const body = await getJson(worldUrl(apiBase, companyId ?? "", `/state?${params}`), "world state");
      return Array.isArray(body.entries)
        ? body.entries.flatMap((entry) => {
            const row = asObject(entry);
            return row && isStringValue(row.key)
              ? [{
                  key: row.key,
                  value: row.value ?? null,
                  revision: count(row.revision),
                  updatedBy: text(row.updated_by),
                  updatedAt: text(row.updated_at),
                }]
              : [];
          })
        : [];
    },
  });
}

function useWorldMutation<I>(
  apiBase: string,
  companyId: string,
  run: (input: I) => Promise<JsonObject>,
) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: run,
    onSettled: () => void client.invalidateQueries({ queryKey: worldKey(apiBase, companyId) }),
  });
}

/** A decision with its note only when the person wrote one. */
export function decisionBody(decision: "accept" | "reject", note: string): JsonObject {
  const body: JsonObject = { decision };
  const trimmed = note.trim();
  if (trimmed) body.note = trimmed;
  return body;
}

export function useDecideWorldDefinition(apiBase: string, companyId: string) {
  return useWorldMutation(apiBase, companyId, (input: { versionId: string; decision: "accept" | "reject"; note: string }) =>
    postJson(
      worldUrl(apiBase, companyId, `/definitions/${encodeURIComponent(input.versionId)}/decision`),
      decisionBody(input.decision, input.note),
      "decide world definition",
    ));
}

export function useRollbackWorldHead(apiBase: string, companyId: string) {
  return useWorldMutation(apiBase, companyId, (input: { name: string; versionId: string }) =>
    postJson(
      worldUrl(apiBase, companyId, `/heads/${encodeURIComponent(input.name)}/rollback`),
      { version_id: input.versionId },
      "roll back world definition",
    ));
}

export function useRetireWorldHead(apiBase: string, companyId: string) {
  return useWorldMutation(apiBase, companyId, (input: { name: string }) =>
    postJson(worldUrl(apiBase, companyId, `/heads/${encodeURIComponent(input.name)}/retire`), {}, "retire world definition"));
}

export function useCallWorld(apiBase: string, companyId: string) {
  return useWorldMutation(apiBase, companyId, (input: { name: string; args: JsonValue[] } | { expression: string }) =>
    postJson(worldUrl(apiBase, companyId, "/calls"), "expression" in input ? { expression: input.expression } : input, "call world"));
}

export function useRequestWorldCapability(apiBase: string, companyId: string) {
  return useWorldMutation(apiBase, companyId, (input: { intent: string }) =>
    postJson(worldUrl(apiBase, companyId, "/requests"), { intent: input.intent }, "request world capability"));
}

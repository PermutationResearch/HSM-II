export const EXECUTION_EVIDENCE_SCHEMA = "hsm.executor_execution_evidence.v2" as const;

/** A known failure may include partial effects; it never promises retry safety. */
export type ToolOutcome =
  | { readonly status: "not_started" | "succeeded" | "failed" | "unknown" }
  | { readonly status: "legacy_unverified"; readonly reported_success: boolean };

export type CleanupStatus = "not_required" | "confirmed" | "unconfirmed" | "unspecified";

export interface ExecutionFacts {
  readonly schema: typeof EXECUTION_EVIDENCE_SCHEMA;
  readonly outcome: ToolOutcome;
  readonly cleanup: CleanupStatus;
  readonly phase: "finished" | "waiting";
}

export function executionStatus(
  facts: ExecutionFacts,
): "success" | "error" | "waiting_for_interaction" {
  if (facts.cleanup === "unconfirmed") return "error";
  if (facts.phase === "waiting")
    return facts.outcome.status === "unknown" && cleanupIsFinal(facts.cleanup)
      ? "waiting_for_interaction"
      : "error";
  return facts.outcome.status === "succeeded" && cleanupIsFinal(facts.cleanup)
    ? "success"
    : "error";
}

export function cleanupIsFinal(cleanup: CleanupStatus): boolean {
  return cleanup === "confirmed" || cleanup === "not_required";
}

export interface ToolResultRecord {
  readonly tool: string;
  readonly source: string;
  readonly callId?: number;
  readonly outcome: ToolOutcome;
  readonly cleanup: CleanupStatus;
  /** Compatibility projection only; outcome is the authority. */
  readonly success: boolean;
}

export function toolResult(
  tool: string,
  source: string,
  input: ToolOutcome | boolean,
  cleanup: CleanupStatus = "unspecified",
  callId?: number,
): ToolResultRecord {
  const outcome: ToolOutcome = Object.freeze(
    typeof input === "boolean"
      ? { status: "legacy_unverified", reported_success: input }
      : { ...input },
  );
  return Object.freeze({
    tool,
    source,
    outcome,
    cleanup,
    ...(callId === undefined ? {} : { callId }),
    get success() {
      return (
        outcome.status === "succeeded" ||
        (outcome.status === "legacy_unverified" && outcome.reported_success)
      );
    },
  });
}

export function requiresReconciliation(
  result: Pick<ToolResultRecord, "outcome" | "cleanup">,
): boolean {
  return (
    result.outcome.status === "unknown" ||
    result.outcome.status === "legacy_unverified" ||
    result.cleanup === "unconfirmed"
  );
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function readOutcome(value: unknown): ToolOutcome | undefined {
  if (!isRecord(value)) return undefined;
  if (
    typeof value.status === "string" &&
    ["not_started", "succeeded", "failed", "unknown"].includes(value.status)
  ) {
    return { status: value.status as "not_started" | "succeeded" | "failed" | "unknown" };
  }
  if (value.status === "legacy_unverified" && typeof value.reported_success === "boolean") {
    return { status: "legacy_unverified", reported_success: value.reported_success };
  }
  return undefined;
}

export function readCleanup(value: unknown): CleanupStatus | undefined {
  return typeof value === "string" &&
    ["not_required", "confirmed", "unconfirmed", "unspecified"].includes(value)
    ? (value as CleanupStatus)
    : undefined;
}

export function readExecutionFacts(value: unknown): ExecutionFacts | undefined {
  if (!isRecord(value) || value.schema !== EXECUTION_EVIDENCE_SCHEMA) return undefined;
  const outcome = readOutcome(value.outcome),
    cleanup = readCleanup(value.cleanup);
  if (
    !outcome ||
    !cleanup ||
    typeof value.phase !== "string" ||
    !["finished", "waiting"].includes(value.phase)
  )
    return undefined;
  if (value.phase === "waiting" && outcome.status !== "unknown") return undefined;
  return {
    schema: EXECUTION_EVIDENCE_SCHEMA,
    outcome,
    cleanup,
    phase: value.phase as "finished" | "waiting",
  };
}

/** Wire evidence is untrusted, even when its producer uses our current schema. */
export function normalizeToolEvidence(raw: unknown): ToolResultRecord {
  const record = isRecord(raw) ? raw : {};
  const validName = (value: unknown): value is string =>
    typeof value === "string" && value.trim().length > 0 && Array.from(value).length <= 256;
  const tool = validName(record.tool) ? record.tool : "unresolved";
  const source = validName(record.source) ? record.source : "unresolved";
  const validCallId =
    record.callId === undefined ||
    (Number.isSafeInteger(record.callId) && Number(record.callId) > 0);
  const callId = validCallId ? (record.callId as number | undefined) : undefined;
  const outcome = readOutcome(record.outcome),
    cleanup = readCleanup(record.cleanup);
  if (!outcome || !cleanup)
    return toolResult(
      tool,
      source,
      { status: "legacy_unverified", reported_success: record.success === true },
      "unspecified",
      callId,
    );
  const typed = toolResult(tool, source, outcome, cleanup, callId);
  if (
    !validName(record.tool) ||
    !validName(record.source) ||
    !validCallId ||
    (record.success !== undefined &&
      (typeof record.success !== "boolean" || record.success !== typed.success))
  ) {
    return toolResult(tool, source, { status: "unknown" }, cleanup, callId);
  }
  return typed;
}

export function unresolvedToolEvidence(result: ToolResultRecord): boolean {
  return requiresReconciliation(result) || !cleanupIsFinal(result.cleanup);
}

export function normalizeExecutionEvidence(
  facts: ExecutionFacts,
  payload: Record<string, unknown>,
): ExecutionFacts {
  const rawTools = Array.isArray(payload.toolResults) ? payload.toolResults : [];
  const terminal = payload.terminal;
  const invalidTerminal =
    terminal !== undefined &&
    (!isRecord(terminal) ||
      typeof terminal.summary !== "string" ||
      !terminal.summary.trim() ||
      Array.from(terminal.summary).length > 12_000);
  const malformedFlags =
    (payload.isError !== undefined && typeof payload.isError !== "boolean") ||
    (payload.ok !== undefined && typeof payload.ok !== "boolean");
  const reportsFailure =
    payload.isError === true ||
    payload.ok === false ||
    (payload.error !== undefined &&
      payload.error !== null &&
      payload.error !== false &&
      payload.error !== "");
  if (
    (payload.toolResults !== undefined && !Array.isArray(payload.toolResults)) ||
    rawTools.length > 256 ||
    rawTools.slice(0, 256).map(normalizeToolEvidence).some(unresolvedToolEvidence) ||
    facts.cleanup === "unconfirmed" ||
    (facts.phase === "waiting" &&
      (facts.outcome.status !== "unknown" || !cleanupIsFinal(facts.cleanup))) ||
    (facts.outcome.status === "succeeded" && !cleanupIsFinal(facts.cleanup)) ||
    (facts.outcome.status === "succeeded" && invalidTerminal) ||
    malformedFlags ||
    ((facts.outcome.status === "succeeded" || facts.phase === "waiting") && reportsFailure) ||
    (payload.status !== undefined && payload.status !== executionStatus(facts))
  ) {
    return { ...facts, outcome: { status: "unknown" }, phase: "finished" };
  }
  return facts;
}

/** Only explicit executor/MCP fields count; output text is never parsed for authority. */
export function declaredExecutionFacts(value: unknown): ExecutionFacts | undefined {
  if (!isRecord(value)) return undefined;
  const wrappers = [value, ...(isRecord(value.result) ? [value.result] : [])];
  const payloads = wrappers.flatMap((wrapper) => [
    wrapper,
    ...(isRecord(wrapper.structuredContent) ? [wrapper.structuredContent] : []),
  ]);
  const declarations = payloads
    .filter((payload) => Object.hasOwn(payload, "executionEvidence"))
    .map((payload) => {
      const facts =
        readExecutionFacts(payload.executionEvidence) ??
        ({
          schema: EXECUTION_EVIDENCE_SCHEMA,
          outcome: { status: "legacy_unverified", reported_success: false },
          cleanup: "unspecified",
          phase: "finished",
        } satisfies ExecutionFacts);
      // A sibling supported envelope can carry tool facts without repeating the
      // run header. Every supported evidence location constrains each declaration.
      return payloads.reduce(
        (current, candidate) => normalizeExecutionEvidence(current, candidate),
        facts,
      );
    });
  if (!declarations.length) return undefined;
  // This boundary flattens a remote run into one local tool receipt. Unlike
  // ordinary run output, that receipt has no separate child-cleanup dimension.
  const childCleanup = payloads.flatMap((payload) => {
    if (payload.toolResults === undefined) return [];
    if (!Array.isArray(payload.toolResults)) return ["unspecified" as const];
    return [
      ...payload.toolResults
        .slice(0, 256)
        .map((raw) =>
          isRecord(raw) ? (readCleanup(raw.cleanup) ?? "unspecified") : "unspecified",
        ),
      ...(payload.toolResults.length > 256 ? ["unspecified" as const] : []),
    ];
  });
  const normalized = declarations[0]!;
  if (declarations.some((facts) => JSON.stringify(facts) !== JSON.stringify(normalized))) {
    return {
      schema: EXECUTION_EVIDENCE_SCHEMA,
      outcome: { status: "unknown" },
      phase: "finished",
      cleanup:
        declarations.some((facts) => facts.cleanup === "unconfirmed") ||
        childCleanup.includes("unconfirmed")
          ? "unconfirmed"
          : "unspecified",
    };
  }
  const cleanup =
    normalized.cleanup === "unconfirmed" || childCleanup.includes("unconfirmed")
      ? "unconfirmed"
      : childCleanup.includes("unspecified")
        ? "unspecified"
        : normalized.cleanup;
  return { ...normalized, cleanup };
}

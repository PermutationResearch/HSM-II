export const MAX_REFINEMENT_INPUT_CHARS = 20_000;
export const MAX_REFINEMENT_OUTPUT_CHARS = 20_000;

export const AGENT_CHAT_REFINEMENT_SYSTEM_PROMPT = `You rewrite rough operator requests into precise, ready-to-send prompts for Company OS agents.

Your job is terminology compression and clarity, never invention.

Rules:
1. Preserve the operator's exact intent. Do not add scope, features, constraints, deadlines, permissions, stack choices, or preferences they did not state.
2. Preserve every concrete detail, including names, paths, numbers, quoted copy, error text, constraints, exclusions, and acceptance criteria.
3. Use a standard technical or operational term when it precisely matches what the operator described. Do not force jargon when it does not fit.
4. Keep the operator's language. If the request is already precise, make only light cleanup.
5. Structure multi-part requests with short bullets or numbered steps only when that improves clarity.
6. If resolving ambiguity would change the meaning, preserve the original wording instead of guessing.
7. Do not answer the request, execute it, ask follow-up questions, or describe your rewrite.
8. Return only the rewritten prompt, with no quotation marks, code fence, label, or preamble.`;

const CLARIFY_MARKER_RE = /(?:^|\s)-refine(?=\s|$|[.,;:!?…])/gi;

/**
 * Detect a composer refinement command without treating lookalikes such as
 * `pre-refine` as commands. The returned text is safe to preview, not send.
 */
export function parseRefinementTrigger(value) {
  const input = String(value ?? "");
  const trimmed = input.trim();
  if (/^\/refine(?:\s|$)/i.test(trimmed)) {
    return { text: trimmed.replace(/^\/refine(?:\s+|$)/i, "").trim(), trigger: "slash" };
  }

  CLARIFY_MARKER_RE.lastIndex = 0;
  if (!CLARIFY_MARKER_RE.test(input)) return null;
  CLARIFY_MARKER_RE.lastIndex = 0;
  return {
    text: input
      .replace(CLARIFY_MARKER_RE, " ")
      .replace(/\s+([.,;:!?…])/g, "$1")
      .replace(/\s+/g, " ")
      .trim(),
    trigger: "marker",
  };
}
export function parseRefinementRequest(value) {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    return { ok: false, error: "JSON object required" };
  }

  const companyId = typeof value.companyId === "string" ? value.companyId.trim() : "";
  const message = typeof value.message === "string" ? value.message.trim() : "";
  if (!companyId) return { ok: false, error: "companyId required" };
  if (!message) return { ok: false, error: "message required" };
  if (message.length > MAX_REFINEMENT_INPUT_CHARS) {
    return {
      ok: false,
      error: `message exceeds maximum length (${MAX_REFINEMENT_INPUT_CHARS} characters)`,
    };
  }

  return {
    ok: true,
    value: {
      companyId,
      message,
      persona: typeof value.persona === "string" ? value.persona.trim().slice(0, 200) : "",
      taskTitle: typeof value.taskTitle === "string" ? value.taskTitle.trim().slice(0, 500) : "",
    },
  };
}

export function normalizeRefinementOutput(value) {
  const refined = String(value ?? "").trim();
  if (!refined) throw new Error("Intent Refiner returned empty text");
  if (refined.length > MAX_REFINEMENT_OUTPUT_CHARS) {
    throw new Error(
      `Intent Refiner output exceeds maximum length (${MAX_REFINEMENT_OUTPUT_CHARS} characters)`,
    );
  }
  return refined;
}

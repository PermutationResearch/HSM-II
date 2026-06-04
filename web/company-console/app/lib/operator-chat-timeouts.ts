/**
 * Company OS operator chat — duration limits kept in sync across:
 * - Next route `maxDuration` (Vercel / App Router)
 * - Browser fallback polling when the NDJSON stream is not used
 *
 * Worker-side wait for execute-worker telemetry is capped separately in
 * `agent-chat-stream-server.ts` / `agent-chat-reply/route.ts` via
 * `HSM_OPERATOR_CHAT_TELEMETRY_WAIT_EXEC_MS` (default: worker timeout + 60s,
 * capped at 900s; max from `HSM_OPERATOR_CHAT_TELEMETRY_WAIT_MAX_MS`).
 * Hosted routes must outlive that window so responses are not truncated.
 */

/** Next.js `export const maxDuration` value in seconds. */
export const OPERATOR_CHAT_ROUTE_MAX_DURATION_SEC = 360;

/** Poll operator thread / llm-context for this long if stream path is bypassed. */
export const OPERATOR_CHAT_CLIENT_POLL_MAX_MS = 360_000;

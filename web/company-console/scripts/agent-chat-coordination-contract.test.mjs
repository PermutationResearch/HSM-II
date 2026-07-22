import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const source = readFileSync(resolve(root, "app/lib/agent-chat-stream-server.ts"), "utf8");

test("AgentChat mirrors only UUID-bound worker handoffs into the durable channel", () => {
  assert.match(source, /mirrorVerifiedAgentChatRunToCoordination/);
  assert.match(source, /UUID_V4_OR_COMPAT_RE/);
  assert.match(source, /unresolved_company_scope/, "opaque harness IDs must be an explicit no-op");
  assert.match(source, /kind: "named", name: "agent-chat"/);
  assert.match(source, /idempotency_key: `agent-chat-worker-handoff:\$\{runId\}`/);
  assert.match(source, /scope: \{ task_id: taskId, run_id: runId \}/);
  assert.match(source, /Authoritative detail remains in agent run/);
  assert.doesNotMatch(source, /assistant_text.*agent-chat-worker-handoff/s, "the coordination message must not mirror transcript text");
  assert.match(source, /phase: "durable_coordination_projection"/);
  assert.match(source, /authority: "agent_run_task_dialogue"/);
});

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import test from "node:test";

import { conversationDeletePath, deleteTaskConversation } from "../app/lib/agent-chat-conversation-delete.ts";

const repoRoot = path.resolve(import.meta.dirname, "..", "..", "..");
const read = (relative) => readFileSync(path.join(repoRoot, relative), "utf8");

test("the console deletes a conversation through the task-scoped proxy path with DELETE", async () => {
  const calls = [];
  const fetchImpl = async (url, init) => {
    calls.push({ url: String(url), method: init?.method });
    return new Response(
      JSON.stringify({ ok: true, context_notes_removed: 7, memory_entries_removed: 2, receipt_id: "r-1" }),
      { status: 200, headers: { "content-type": "application/json" } },
    );
  };
  const result = await deleteTaskConversation("http://console.test/", "0f1e2d3c-0000-4000-8000-000000000001", fetchImpl);
  assert.deepEqual(calls, [
    { url: "http://console.test/api/company/tasks/0f1e2d3c-0000-4000-8000-000000000001/conversation", method: "DELETE" },
  ]);
  assert.deepEqual(result, { ok: true, contextNotesRemoved: 7, memoryEntriesRemoved: 2, receiptId: "r-1" });
});

test("failures surface the server's message and never claim success", async () => {
  const forbidden = async () => new Response(JSON.stringify({ error: "delegation required" }), { status: 403 });
  const result = await deleteTaskConversation("http://console.test", "abc", forbidden);
  assert.deepEqual(result, { ok: false, status: 403, message: "delegation required" });
  const empty = await deleteTaskConversation("http://console.test", "   ", forbidden);
  assert.equal(empty.ok, false);
  assert.equal(conversationDeletePath(" t/1 "), "/api/company/tasks/t%2F1/conversation");
});

test("the Rust route exists, is handler-owned, purges both stores, and leaves a receipt", () => {
  const tasks = read("src/company_os/http_tasks.rs");
  const ops = read("src/company_os/http_ops.rs");
  assert.match(tasks, /"\/api\/company\/tasks\/:task_id\/conversation",\s*delete\(delete_task_conversation\)/, "route must be registered");
  const handlerStart = tasks.indexOf("async fn delete_task_conversation(");
  assert.ok(handlerStart > 0, "handler must exist");
  const handler = tasks.slice(handlerStart, tasks.indexOf("\n}\n", handlerStart));
  assert.match(handler, /task_mutation_guard_tx\(/, "handler must hold the task mutation guard");
  assert.match(handler, /SCOPE_MEMORY/, "handler must take the memory authority lock before deleting memory rows");
  assert.match(handler, /UPDATE tasks SET context_notes = '\[\]'::jsonb/, "handler must clear the task's stigmergic notes");
  assert.match(handler, /DELETE FROM company_memory_entries/, "handler must delete the chat's memory entries");
  assert.match(handler, /'agent_chat_compaction', 'agent_chat_conversation'/, "memory deletion must be limited to chat-written sources");
  assert.match(handler, /"task_conversation_deleted"/, "handler must write a task receipt");
  assert.match(ops, /MutationRoutePattern::template\("\/api\/company\/tasks\/\*\/conversation"\)/, "route must be in the handler-owned admission registry");
});

test("the delete control is mounted in the chat header and clears local state only after the server confirms", () => {
  const rail = read("web/company-console/app/components/console/WorkspaceRightRail.tsx");
  assert.match(rail, /<WorkspaceConversationDeleteButton/, "rail must mount the delete control");
  assert.match(rail, /onDeleted=\{resetAgentSessionCache\}/, "local reset must run as the post-delete callback");
  const button = read("web/company-console/app/components/console/WorkspaceConversationDeleteButton.tsx");
  const serverCall = button.indexOf("await deleteTaskConversation(");
  const localClear = button.indexOf("onDeleted()");
  assert.ok(serverCall > 0 && localClear > serverCall, "the server call must precede the local clear");
  assert.match(button, /if \(!result\.ok\) \{\s*onError\(result\.message\);\s*return;/, "a failed delete must not clear local state");
});

import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { resolve } from "node:path";

import {
  AGENT_CHAT_MAX_REQUEST_BYTES,
  AgentChatRequestBodyTooLargeError,
  parseAgentChatTurnRequest,
  readAgentChatRequestBody,
} from "../app/lib/agent-chat-turn-request.ts";

function exactJsonBody(byteLength) {
  const prefix = '{"padding":"';
  const suffix = '"}';
  return `${prefix}${"x".repeat(byteLength - prefix.length - suffix.length)}${suffix}`;
}

function chunkedRequest(chunks) {
  const body = new ReadableStream({
    start(controller) {
      for (const chunk of chunks) controller.enqueue(new TextEncoder().encode(chunk));
      controller.close();
    },
  });
  return {
    request: new Request("http://company-os.test/api/agent-chat-reply", {
      method: "POST",
      body,
      duplex: "half",
      headers: { "content-type": "application/json" },
    }),
  };
}

test("bounded AgentChat body reader accepts a body exactly at the byte limit", async () => {
  const raw = exactJsonBody(AGENT_CHAT_MAX_REQUEST_BYTES);
  const { request } = chunkedRequest([raw.slice(0, 17), raw.slice(17)]);

  const parsed = await readAgentChatRequestBody(request);

  assert.equal(parsed?.padding?.length, AGENT_CHAT_MAX_REQUEST_BYTES - '{"padding":"'.length - '"}'.length);
});

test("bounded AgentChat body reader cancels and rejects a chunked body one byte over", async () => {
  const raw = exactJsonBody(AGENT_CHAT_MAX_REQUEST_BYTES);
  const { request } = chunkedRequest([
    raw.slice(0, 17),
    raw.slice(17),
    "x",
  ]);

  await assert.rejects(
    readAgentChatRequestBody(request),
    (error) => error instanceof AgentChatRequestBodyTooLargeError,
  );
});

test("AgentChat skill routing defaults to advisory recommend and validates the closed mode set", () => {
  const base = { companyId: "company-1", taskId: "task-1", persona: "Maya", notes: [] };
  const defaulted = parseAgentChatTurnRequest(base);
  assert.equal(defaulted.ok, true);
  assert.equal(defaulted.ok && defaulted.request.skillSelectionMode, "recommend");

  const autoLoad = parseAgentChatTurnRequest({ ...base, skill_selection_mode: "auto_load" });
  assert.equal(autoLoad.ok, true);
  assert.equal(autoLoad.ok && autoLoad.request.skillSelectionMode, "auto_load");

  const rejected = parseAgentChatTurnRequest({ ...base, skillSelectionMode: "execute_everything" });
  assert.deepEqual(rejected, {
    ok: false,
    status: 400,
    code: "agent_chat_skill_selection_mode_invalid",
    message: "skillSelectionMode must be off, recommend, or auto_load",
  });
});

test("AgentChat routes and worker/provider seams carry the request abort signal", async () => {
  const root = resolve(import.meta.dirname, "..");
  const [jsonRoute, streamRoute, streamServer, workerServer] = await Promise.all([
    readFile(resolve(root, "app/api/agent-chat-reply/route.ts"), "utf8"),
    readFile(resolve(root, "app/api/agent-chat-reply/stream/route.ts"), "utf8"),
    readFile(resolve(root, "app/lib/agent-chat-stream-server.ts"), "utf8"),
    readFile(resolve(root, "app/lib/agent-chat-server.ts"), "utf8"),
  ]);

  assert.match(jsonRoute, /signal: req\.signal/);
  assert.match(streamRoute, /signal: req\.signal/);
  assert.match(streamServer, /signal,\s*\n\s*\}\);/);
  assert.match(workerServer, /execute-worker[\s\S]{0,500}signal: params\.signal/);
  assert.match(workerServer, /pollWorkerTelemetry[\s\S]{0,500}signal: params\.signal/);
});

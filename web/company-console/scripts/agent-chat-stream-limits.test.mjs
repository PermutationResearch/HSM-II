import assert from "node:assert/strict";
import test from "node:test";

import {
  AgentChatStreamBudgetError,
  appendAgentChatResponseText,
  appendAgentChatStreamBuffer,
  MAX_AGENT_CHAT_RESPONSE_CHARS,
  MAX_AGENT_CHAT_STREAM_BUFFER_CHARS,
} from "../app/lib/agent-chat-stream-limits.ts";

test("stream limits reject oversized response text", () => {
  assert.throws(
    () => appendAgentChatResponseText("x".repeat(MAX_AGENT_CHAT_RESPONSE_CHARS), "y"),
    /stream text budget/,
  );
});

test("stream limits reject an unterminated oversized line", () => {
  assert.throws(
    () => appendAgentChatStreamBuffer("x".repeat(MAX_AGENT_CHAT_STREAM_BUFFER_CHARS), "y"),
    /line buffer budget/,
  );
});

test("stream budget errors are not treated as malformed provider chunks", () => {
  assert.throws(
    () => appendAgentChatResponseText("x".repeat(MAX_AGENT_CHAT_RESPONSE_CHARS), "y"),
    AgentChatStreamBudgetError,
  );
  assert.equal(
    new Error("AgentChat provider response exceeded the stream text budget") instanceof AgentChatStreamBudgetError,
    false,
  );
});

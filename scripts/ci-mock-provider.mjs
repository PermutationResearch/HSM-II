#!/usr/bin/env node
// Deterministic local stand-ins for the cognitive provider lanes.
// Speaks OpenAI chat/completions, Anthropic messages, and a tiny Ollama API.
// CI uses this when the matching live credential is absent. Real keys still
// take the live path. Nothing here is a vendor credential.

import { writeSync } from "node:fs";
import { createServer } from "node:http";

const port = Number(process.env.CI_MOCK_PROVIDER_PORT || 0);
const reply =
  process.env.CI_MOCK_PROVIDER_REPLY ||
  "POST and GET with JWT bearer tokens for tasks, projects, and users.";

function json(res, status, body) {
  const text = JSON.stringify(body);
  res.writeHead(status, {
    "content-type": "application/json",
    "content-length": Buffer.byteLength(text),
  });
  res.end(text);
}

function read(req) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    req.on("data", (chunk) => chunks.push(chunk));
    req.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
    req.on("error", reject);
  });
}

const server = createServer(async (req, res) => {
  const url = new URL(req.url || "/", "http://127.0.0.1");
  if (req.method === "GET" && (url.pathname === "/api/tags" || url.pathname === "/v1/models")) {
    return json(res, 200, {
      models: [{ name: "hsm-smoke:1b", model: "hsm-smoke:1b" }],
      data: [{ id: "gpt-4o-mini" }],
    });
  }
  if (req.method === "GET" && url.pathname === "/api/version") {
    return json(res, 200, { version: "ci-mock" });
  }
  if (req.method !== "POST") return json(res, 404, { error: "not found" });
  const raw = await read(req);
  let body = {};
  try {
    body = raw ? JSON.parse(raw) : {};
  } catch {
    return json(res, 400, { error: "invalid json" });
  }
  const model = body.model || "ci-mock";
  if (url.pathname.endsWith("/chat/completions") || url.pathname.endsWith("/v1/chat/completions")) {
    return json(res, 200, {
      id: "ci-mock",
      object: "chat.completion",
      model,
      choices: [
        { index: 0, message: { role: "assistant", content: reply }, finish_reason: "stop" },
      ],
      usage: { prompt_tokens: 8, completion_tokens: 16, total_tokens: 24 },
    });
  }
  if (url.pathname.endsWith("/messages") || url.pathname.endsWith("/v1/messages")) {
    return json(res, 200, {
      id: "ci-mock",
      type: "message",
      role: "assistant",
      model,
      content: [{ type: "text", text: reply }],
      stop_reason: "end_turn",
      usage: { input_tokens: 8, output_tokens: 16 },
    });
  }
  if (url.pathname === "/api/chat" || url.pathname === "/api/generate") {
    return json(res, 200, {
      model,
      message: { role: "assistant", content: reply },
      response: reply,
      done: true,
      eval_count: 8,
    });
  }
  json(res, 404, { error: `no mock for ${url.pathname}` });
});

server.listen(port, "127.0.0.1", () => {
  const address = server.address();
  // writeSync so a parent waiting on a pipe sees the port immediately.
  writeSync(1, `${address.port}\n`);
});

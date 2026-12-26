import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import test from "node:test";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(new URL("./ci-mock-provider.mjs", import.meta.url));

async function start(t) {
  const child = spawn(process.execPath, [script], {
    env: { ...process.env, CI_MOCK_PROVIDER_PORT: "0" },
    stdio: ["ignore", "pipe", "inherit"],
  });
  t.after(() => child.kill());
  let text = "";
  child.stdout.on("data", (chunk) => {
    text += chunk;
  });
  const started = Date.now();
  while (!text.includes("\n") && Date.now() - started < 5000) {
    await new Promise((done) => setTimeout(done, 20));
  }
  const chunk = text;
  const port = Number(String(chunk).trim());
  assert.ok(port > 0);
  return `http://127.0.0.1:${port}`;
}

test("mock provider answers OpenAI, Anthropic and Ollama shapes", async (t) => {
  const base = await start(t);
  const openai = await fetch(`${base}/v1/chat/completions`, {
    method: "POST",
    headers: { "content-type": "application/json", authorization: "Bearer ci-mock" },
    body: JSON.stringify({ model: "gpt-4o-mini", messages: [{ role: "user", content: "hi" }] }),
  });
  assert.equal(openai.status, 200);
  const openaiBody = await openai.json();
  assert.match(openaiBody.choices[0].message.content, /JWT/);

  const anthropic = await fetch(`${base}/v1/messages`, {
    method: "POST",
    headers: { "content-type": "application/json", "x-api-key": "ci-mock" },
    body: JSON.stringify({ model: "claude", messages: [{ role: "user", content: "hi" }] }),
  });
  assert.equal(anthropic.status, 200);
  const anthropicBody = await anthropic.json();
  assert.match(anthropicBody.content[0].text, /JWT/);

  const tags = await fetch(`${base}/api/tags`);
  assert.equal(tags.status, 200);
  const chat = await fetch(`${base}/api/chat`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ model: "hsm-smoke:1b", messages: [{ role: "user", content: "hi" }] }),
  });
  const chatBody = await chat.json();
  assert.equal(chatBody.done, true);
  assert.ok(chatBody.eval_count > 0);
});

test("provider lane fills a missing OpenAI key from the local mock", async () => {
  const { spawnSync } = await import("node:child_process");
  const lane = fileURLToPath(new URL("./ci-provider-lane.sh", import.meta.url));
  const ran = spawnSync(
    "bash",
    ["-c", `. "${lane}" openai; printf '%s %s' "$OPENAI_API_KEY" "$OPENAI_BASE_URL"`],
    {
      encoding: "utf8",
      timeout: 8000,
      env: { ...process.env, OPENAI_API_KEY: "", OPENAI_BASE_URL: "" },
    },
  );
  assert.equal(ran.status, 0, ran.stderr);
  assert.match(ran.stdout, /^ci-mock-openai http:\/\/127\.0\.0\.1:[1-9][0-9]*\/v1$/);
  const pid = Number((/CI_MOCK_PROVIDER_PID=([1-9][0-9]*)/.exec(ran.stderr) || [])[1]);
  if (pid > 0) process.kill(pid);
});

import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import test from "node:test";

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");

const agentChatSource = () => {
  const extracted = new URL("../src/company_os/http_companies.rs", import.meta.url);
  return existsSync(extracted) ? read("src/company_os/http_companies.rs") : read("src/company_os/http_api.rs");
};

test("native worker retains its versioned exact-prompt envelope and redacted projection", () => {
  const worker = read("src/company_os/http_worker.rs");
  const runs = read("src/company_os/agent_runs.rs");
  assert.match(worker, /company_os\.native_worker_execution_envelope\.v1/);
  assert.match(worker, /prompt_raw: String/);
  assert.match(worker, /prompt_digest: String/);
  assert.match(worker, /Sha256::digest\(self\.prompt_raw\.as_bytes\(\)\)/);
  assert.match(worker, /'execution_envelope', \$7::jsonb/);
  assert.match(runs, /"prompt_digest": envelope\.get\("prompt_digest"\)/);
  assert.doesNotMatch(runs, /"prompt_raw": envelope\.get/);
});

test("Agent Chat persists its start receipt before execution and settles both outcomes", () => {
  const source = agentChatSource();
  const start = source.indexOf("prompt_receipts::start_agent_chat_run");
  const execute = source.indexOf("agent.handle_message(msg)", start);
  const success = source.indexOf('prompt_receipts::settle_agent_chat_run', execute);
  const secondSettlement = source.indexOf('prompt_receipts::settle_agent_chat_run', success + 1);
  assert.ok(start >= 0, "Agent Chat must persist a prompt receipt");
  assert.ok(execute > start, "the start receipt must commit before agent execution");
  assert.ok(success > execute, "a terminal path must settle after execution");
  assert.ok(secondSettlement > success, "success and error must both settle the run");
});

test("inventory metadata is never mislabeled as effective instruction content", () => {
  const receipts = read("src/company_os/prompt_receipts.rs");
  assert.doesNotMatch(receipts, /list_agent_markdown_instructions/);
  assert.doesNotMatch(receipts, /modified_at|file_size|mtime/);
});

test("the reviewed matrix names every requested production surface and exclusion", () => {
  const matrix = read("docs/company-os/EFFECTIVE_PROMPT_DIGEST_RECEIPTS.md");
  for (const required of [
    "Native Hermes worker",
    "RLM REPL",
    "Coding worker",
    "Vendor CLI",
    "Agent Chat",
    "Remote daemon",
    "Eval and meta-harness",
    "External adapters",
    "list_agent_markdown_instructions",
    "resume",
    "read projection",
  ]) {
    assert.ok(matrix.includes(required), `coverage matrix must name ${required}`);
  }
});

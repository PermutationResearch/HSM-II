import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");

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
  const source = read("src/company_os/http_companies.rs").match(
    /async fn run_admitted_agent_chat_inner\([\s\S]*?\n\}/,
  )?.[0];
  assert.ok(source, "missing admitted Agent Chat turn");
  const start = source.indexOf("prompt_receipts::start_agent_chat_run(");
  const execute = source.indexOf(".run_turn_with_cancel(prompt,");
  assert.ok(start >= 0 && execute > start, "persist the prompt before executing the turn");
  assert.match(
    source.slice(start, execute),
    /\.await\s*\{[\s\S]*?return \(\s*StatusCode::INTERNAL_SERVER_ERROR/,
  );
  const receipts = read("src/company_os/prompt_receipts.rs");
  const startBody = receipts.match(/async fn start_agent_chat_run\([\s\S]*?\n\}/)?.[0];
  assert.ok(startBody?.includes("tx.commit().await?;"), "start transaction must commit");
  const terminal = source.slice(execute);
  const success = terminal.indexOf("Ok(reply) => {");
  const failure = terminal.indexOf("Err(e) => {", success);
  assert.ok(success >= 0 && failure > success, "missing terminal branches");
  assert.match(
    terminal.slice(success, failure),
    /agent_chat_queue::settle\(pool, company_id, thread_id, run_id, &reply\)\s*\.await/,
  );
  const queue = read("src/company_os/agent_chat_queue.rs").match(
    /pub async fn settle\([\s\S]*?\n\}/,
  )?.[0];
  assert.match(
    queue,
    /prompt_receipts::settle_agent_chat_run_tx\(&mut tx, company_id, run_id, "success"\)\s*\.await\?;[\s\S]*tx\.commit\(\)\.await\?;/,
  );
  const failedTurn = terminal.slice(failure).replace(/\s+/g, " ");
  assert.match(failedTurn, /let terminal_status = if [^{]+\{ "cancelled" \} else \{ "error" \};/);
  assert.ok(
    failedTurn.includes(
      "prompt_receipts::settle_agent_chat_run( pool, company_id, run_id, terminal_status, ) .await",
    ),
    "error and cancellation must settle the same run",
  );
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

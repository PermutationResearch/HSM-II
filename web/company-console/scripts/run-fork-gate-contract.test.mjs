import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(ROOT, path), "utf8");

test("the Console exposes the authenticated Gate selection seam", () => {
  const client = read("app/lib/run-story.ts");
  const rust = read("../../src/company_os/run_fork/flywheel_gate.rs");
  const route = read("../../src/company_os/run_fork_execution.rs");

  assert.match(client, /selectRunForkWinner/);
  assert.match(
    client,
    /run-forks\/\$\{encodeURIComponent\(forkId\)\}\/select/,
  );
  assert.match(client, /winner_branch_id: winnerBranchId/);
  assert.match(client, /rationale: rationale\.trim\(\)/);
  assert.match(client, /hsm\.company_os\.run_fork_gate_selection\.v1/);
  assert.match(client, /x-hsm-principal-token/);
  assert.match(rust, /company_select_flywheel_choice_run_fork_winner_with_spend/);
  assert.match(route, /\/api\/company\/companies\/:company_id\/run-forks\/:fork_id\/select/);
});

test("the Gate client cannot submit a score or spend amount", () => {
  const client = read("app/lib/run-story.ts");
  const selection = client.slice(client.indexOf("export async function selectRunForkWinner"));
  const request = selection.slice(selection.indexOf("body: JSON.stringify"), selection.indexOf("const body"));

  assert.match(request, /winner_branch_id/);
  assert.match(request, /rationale/);
  assert.doesNotMatch(request, /score|spend|total_amount|evidence_digest/);
});

test("Gate refusal remains an explicit client error with the server code", () => {
  const client = read("app/lib/run-story.ts");
  const selection = client.slice(client.indexOf("export async function selectRunForkWinner"));

  assert.match(selection, /body\.code/);
  assert.match(selection, /Gate selection response uses an unsupported schema/);
  assert.match(selection, /missing durable winner evidence/);
});

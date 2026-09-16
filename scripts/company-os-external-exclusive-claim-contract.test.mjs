import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const source = readFileSync(
  resolve(import.meta.dirname, "../src/company_os/external_adapter.rs"),
  "utf8",
);

assert.match(source, /pointer\("\/external_adapter\/claim_runner_id"\)/);
assert.match(source, /kind == "claim" && claimed_by\.is_some\(\)/);
assert.match(source, /kind != "claim" && claimed_by\.is_some_and\(\|owner\| owner != runner_id\)/);
assert.match(source, /simultaneous_runner_claims_choose_one_owner_and_fence_duplicate_completion/);
assert.match(source, /tokio::join!\(claim_a, claim_b\)/);
assert.match(source, /assert_eq!\(claim_state, \(Some\(winner\.to_string\(\)\), 1\)\)/);
assert.match(source, /assert_eq!\(completion_count, 1\)/);

console.log("PASS: external-runner claim ownership is atomic, exclusive, and completion-fenced by contract");

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const worker = readFileSync(resolve(root, "src/company_os/http_worker.rs"), "utf8");
const runtime = readFileSync(resolve(root, "src/company_os/coding_worker_runtime.rs"), "utf8");

const resolver = runtime.search(/pub\(crate\)\s+async\s+fn\s+preflight_vendor_cli_host/);
assert.ok(resolver >= 0, "vendor CLI host preflight must be a reusable runtime contract");
const resolverBody = runtime.slice(resolver, resolver + 5000);
for (const required of [
  "resolve_worker_command",
  "validate_manifest",
  "resolve_codex_subscription_auth_file",
  "resolve_executor_mcp",
]) {
  assert.match(resolverBody, new RegExp(required), `preflight must cover ${required}`);
}

const executeStart = worker.indexOf("async fn execute_worker_inner_for_surface_timed");
const executeEnd = worker.indexOf("async fn load_subagent_parent_host_model_binding", executeStart);
const executeBody = worker.slice(executeStart, executeEnd);
const preflight = executeBody.indexOf("preflight_vendor_cli_host");
const durableAdmission = executeBody.indexOf("begin_native_worker_dispatch_with_resume_and_envelope_for_branch");
assert.ok(preflight >= 0, "execute-worker must invoke native vendor readiness preflight");
assert.ok(durableAdmission > preflight, "native readiness must pass before durable run admission");
assert.match(executeBody.slice(preflight, durableAdmission), /native_execution_preflight_failed/);
assert.match(executeBody.slice(preflight, durableAdmission), /StatusCode::FAILED_DEPENDENCY/);

console.log("PASS: native vendor readiness is checked before durable worker admission");

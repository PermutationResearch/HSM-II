#!/usr/bin/env node
import { createHash } from "node:crypto";
import { issueFromShow, revisionFingerprint } from "./lib/bead-fingerprint.mjs";
import { readFileSync, realpathSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { apiRequest, executeObservedBoundary, executorCall, resolveWorkerConfig, runGoverned } from "./company-os-beads-outbox-worker.mjs";
import { createWorkerIdentity } from "./lib/beads-outbox-worker-identity.mjs";
import { publishWorldRepairGates } from "./lib/world-repair-gates.mjs";
import { publicationDigest, validatePublication } from "./lib/world-repair-bead.mjs";
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
export function resolveRepairWorkerConfig(env = process.env) {
  const config = resolveWorkerConfig(env);
  const bindingPath = env.HSM_BR_BV_BINDING_FILE || resolve(config.repoRoot, ".env.br-bv.local");
  const binding = Object.fromEntries(readFileSync(bindingPath, "utf8").split(/\r?\n/).map((line) => /^([A-Z][A-Z0-9_]*)=(.*)$/.exec(line.trim())).filter(Boolean).map((m) => [m[1], m[2].trim()]));
  if (binding.HSM_COMPANY_ID !== config.companyId) throw new Error("repair worker company must match configured ledger binding");
  const workspaceId = env.HSM_WORLD_REPAIR_WORKSPACE_ID || binding.HSM_WORLD_REPAIR_WORKSPACE_ID;
  if (!UUID.test(workspaceId || "")) throw new Error("HSM_WORLD_REPAIR_WORKSPACE_ID is required");
  return { ...config, workspaceId, ledgerPath: realpathSync(resolve(config.repoRoot, ".beads")) };
}
// This ordinary runtime request retains the builder principal. The dispatch
// adapter validates the exact task/company path before crossing this boundary.
export async function dispatchRepairRequest(config, path, { body, principalToken = config.principalToken, fetchImpl = fetch } = {}) {
  const native = /^\/api\/company\/tasks\/([0-9a-f-]+)\/execute-worker$/.exec(path);
  if (path !== `/api/company/companies/${config.companyId}/external-adapter/wake` && !(native && UUID.test(native[1]))) throw new Error("refused non-runtime repair dispatch path");
  const headers = { accept: "application/json", "content-type": "application/json" };
  if (principalToken) headers["x-hsm-principal-token"] = principalToken;
  if (config.bearerToken) headers.authorization = `Bearer ${config.bearerToken}`;
  const response = await fetchImpl(`${config.apiBase}${path}`, { method: "POST", headers, body: JSON.stringify(body), redirect: "error", signal: AbortSignal.timeout(15_000) });
  if (!response.ok) { const error = new Error(`repair dispatch HTTP ${response.status}`); error.status = response.status; throw error; }
  return response.json();
}
export async function drainRepairOnce(config, { request = apiRequest, command = runGoverned, dispatchRequest = dispatchRepairRequest } = {}) {
  const base = `/api/company/companies/${config.companyId}/world`;
  const enrolled = await request(config, `${base}/repair-enrollment`);
  const enrollment = enrolled?.enrollment;
  if (!enrollment || (!enrollment.observe && !enrollment.publish) || enrollment.workspace_id !== config.workspaceId || enrollment.ledger_path !== config.ledgerPath) throw new Error("repair publishing enrollment does not match configured ledger");
  if (enrollment.observe) await request(config, `${base}/repairs/intake`, { method: "POST", body: { limit: config.limit } });
  if (!enrollment.publish) return [];
  const listed = { repairs: [] };
  let cursor = null;
  const seenEpisodes = new Set();
  for (let page = 0; ; page += 1) {
    if (page >= 100) throw new Error("repair queue exceeds bounded complete snapshot; no effects executed");
    const response = await request(config, `${base}/repairs${cursor ? `?after=${encodeURIComponent(cursor)}&limit=100` : ""}`);
    if (!Array.isArray(response.repairs)) throw new Error("invalid repair queue response");
    for (const episode of response.repairs) {
      if (!UUID.test(episode.id || "") || episode.company_id !== config.companyId || seenEpisodes.has(episode.id)) throw new Error("malformed, duplicate or cross-company repair episode");
      seenEpisodes.add(episode.id);
    }
    listed.repairs.push(...response.repairs);
    if (!response.has_more) break;
    if (!UUID.test(response.cursor || "") || response.cursor === cursor || !response.repairs.length) throw new Error("invalid repair queue cursor");
    cursor = response.cursor;
  }
  const results = [];
  const eligible = listed.repairs.filter((episode) => ["queued", "publishing"].includes(episode.stage || episode.state) || ((episode.stage || episode.state) === "reconciliation_required" && !episode.bead_id));
  for (const episode of eligible.slice(0, config.limit)) {
    if (!UUID.test(episode.id || "") || episode.company_id !== config.companyId) throw new Error("malformed or cross-company repair episode");
    const path = `${base}/repairs/${episode.id}/publication`;
    let begun;
    try { begun = await request(config, `${path}/begin`, { method: "POST", body: { workspace_id: config.workspaceId, ledger_path: config.ledgerPath } }); }
    catch (error) { if ([409, 429].includes(error.status)) { results.push({ episode_id: episode.id, operation: "publication", status: "server_refused", http_status: error.status }); continue; } throw error; }
    const publication = begun.publication;
    const payload = validatePublication(publication?.payload);
    if (payload.companyId !== config.companyId || payload.episodeId !== episode.id || publication.external_ref !== payload.externalRef || publication.payload_sha256 !== publicationDigest(payload) || !UUID.test(publication.intent_id || "") || !UUID.test(publication.lease_id || "")) throw new Error("immutable publication or tenant binding mismatch");
    const result = command(config, ["ensure-world-repair", "--payload", JSON.stringify(payload)]);
    let ensured = null;
    try { ensured = JSON.parse(result.stdout); } catch {}
    const observed = result.status === 0 && ensured?.externalRef === payload.externalRef && ensured?.payloadDigest === publication.payload_sha256 && /^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/.test(ensured.beadId || "");
    const body = { intent_id: publication.intent_id, lease_id: publication.lease_id, payload_sha256: publication.payload_sha256, external_ref: payload.externalRef, bead_id: observed ? ensured.beadId : null, status: observed ? "observed" : "ambiguous", error: observed ? null : "governed publication/readback was not confirmed" };
    // No retry of this observation here. A lost response is reconciled through
    // the persisted intent and exact external-reference lookup on the next drain.
    await request(config, `${path}/observe`, { method: "POST", body });
    results.push({ episode_id: episode.id, status: body.status, bead_id: body.bead_id });
  }
  for (const episode of listed.repairs.filter((row) => (row.stage || row.state) === "reconciliation_required" && row.bead_id).slice(0, config.limit)) {
    const path = `${base}/repairs/${episode.id}/publication/reconcile`;
    const binding = { workspace_id: config.workspaceId, ledger_path: config.ledgerPath };
    let begun;
    try { begun = await request(config, path, { method: "POST", body: binding }); }
    catch (error) { if (error.status === 409) { results.push({ episode_id: episode.id, operation: "reconcile", status: "awaiting_review" }); continue; } throw error; }
    const intent = begun.reconciliation;
    if (!UUID.test(intent?.intent_id || "") || !UUID.test(intent.lease_id || "") || intent.bead_id !== episode.bead_id || intent.external_ref !== `companyos-world-repair:${config.companyId}:${episode.id}` || (!Number.isSafeInteger(intent.generation) || intent.generation < 1)) throw new Error("reconciliation identity mismatch");
    if (intent.status === "observed") continue;
    const show = () => {
      const result = command(config, ["show", intent.bead_id, "--json", "--no-auto-import", "--no-auto-flush"]);
      if (result.status !== 0) throw new Error("reconciliation readback unavailable");
      const issue = issueFromShow(JSON.parse(result.stdout));
      if (issue?.id !== intent.bead_id || issue.external_ref !== intent.external_ref) throw new Error("reconciliation bead identity mismatch");
      return issue;
    };
    let status = "ambiguous", resultDigest = null;
    try {
      const before = show();
      if (before.status === "closed") {
        const reopened = command(config, ["reopen", intent.bead_id, "--reason", `World repair generation ${intent.generation}: stale external closure reconciliation`, "--if-revision", revisionFingerprint(before), "--json"]);
        if (reopened.status !== 0) throw new Error("governed reopen unconfirmed");
      } else if (before.status !== "open") throw new Error("unexpected reconciliation external status");
      const first = show(), second = show();
      const revision = revisionFingerprint(first);
      if (first.status !== "open" || second.status !== "open" || revision !== revisionFingerprint(second)) throw new Error("reconciliation readback unstable");
      resultDigest = createHash("sha256").update(JSON.stringify({ schema: "hsm.world_repair_reopen_readback.v1", bead_id: intent.bead_id, external_ref: intent.external_ref, status: "open", revision })).digest("hex");
      status = "observed";
    } catch {}
    if (!resultDigest) resultDigest = createHash("sha256").update(JSON.stringify({ schema: "hsm.world_repair_reopen_readback.v1", bead_id: intent.bead_id, external_ref: intent.external_ref, status: "ambiguous" })).digest("hex");
    await request(config, path, { method: "POST", body: { ...binding, observation: { intent_id: intent.intent_id, lease_id: intent.lease_id, generation: intent.generation, bead_id: intent.bead_id, external_ref: intent.external_ref, status, external_status: status === "observed" ? "open" : "unknown", result_digest: resultDigest } } });
    results.push({ episode_id: episode.id, operation: "reconcile", status });
  }
  for (const episode of listed.repairs.filter((row) => ["verified", "verification_failed"].includes(row.stage || row.state)).slice(0, config.limit)) {
    if (!UUID.test(episode.id || "") || episode.company_id !== config.companyId) throw new Error("malformed or cross-company gate episode");
    const path = `${base}/repairs/${episode.id}/gates`;
    let evidence;
    try { evidence = await request(config, path); }
    catch (error) { if (error.status === 409) { results.push({ episode_id: episode.id, operation: "gates", status: "awaiting_verification" }); continue; } throw error; }
    if (!UUID.test(evidence.intent_id || "") || !UUID.test(evidence.lease_id || "") || evidence.bead_id !== episode.bead_id) throw new Error("gate publication lease or bead mismatch");
    // Exact server-authored evidence already observed is durable. The external
    // close can precede HTTP settlement; a closed bead has no close transition
    // to re-report and must not downgrade this confirmed gate intent.
    if (evidence.status === "observed") continue;
    let status = "observed";
    try { publishWorldRepairGates(config, evidence, command); } catch { status = "ambiguous"; }
    await request(config, `${path}/observe`, { method: "POST", body: { intent_id: evidence.intent_id, lease_id: evidence.lease_id, generation: evidence.generation, evidence_digest: evidence.evidence_digest, status } });
    results.push({ episode_id: episode.id, operation: "gates", status });
  }

  if (enrollment.unattended === true && UUID.test(enrollment.decision_receipt_id || "") && UUID.test(enrollment.builder_agent_id || "")) {
    for (const episode of listed.repairs.filter((row) => (row.stage || row.state) === "published" && row.bead_id && UUID.test(row.task_id || "")).slice(0, config.limit)) {
      const shown = command(config, ["show", episode.bead_id, "--json"]);
      let issue; try { issue = issueFromShow(JSON.parse(shown.stdout)); } catch {}
      if (shown.status !== 0 || issue?.id !== episode.bead_id || issue.external_ref !== `companyos-world-repair:${config.companyId}:${episode.id}`) throw new Error("claim bead identity mismatch");
      let prepared;
      try { prepared = await request(config, `${base}/repairs/${episode.id}/claim`, { method: "POST", body: { workspace_id: config.workspaceId, ledger_path: config.ledgerPath } }); }
      catch (error) { if ([409, 429].includes(error.status)) { results.push({ episode_id: episode.id, operation: "claim", status: "awaiting_admission" }); continue; } throw error; }
      const operation = prepared.operation;
      if (prepared.builder_agent_id !== enrollment.builder_agent_id || typeof prepared.builder_actor !== "string" || !prepared.builder_actor.trim() || prepared.builder_actor.length > 128 || operation?.company_id !== config.companyId || operation.task_id !== episode.task_id || operation.bead_id !== episode.bead_id || operation.operation !== "claim") throw new Error("reviewed builder claim identity mismatch");
      const claimed = await executeObservedBoundary({ ...config, actor: prepared.builder_actor }, operation, { request, command });
      results.push({ episode_id: episode.id, operation: "claim", ...claimed });
      if (!["applied", "applied_from_readback", "already_applied"].includes(claimed.outcome)) continue;
      let dispatch;
      try { dispatch = await request(config, `${base}/repairs/${episode.id}/dispatch`); }
      catch (error) { if ([409, 429].includes(error.status)) { results.push({ episode_id: episode.id, operation: "dispatch", status: "awaiting_admission" }); continue; } throw error; }
      if (["already_started", "not_runnable"].includes(dispatch.kind) || ["already_started", "human_review", "humanreview"].includes(dispatch.status)) continue;
      const expectedPath = dispatch.kind === "native" ? `/api/company/tasks/${episode.task_id}/execute-worker` : dispatch.kind === "external" ? `/api/company/companies/${config.companyId}/external-adapter/wake` : null;
      if (!expectedPath || dispatch.path !== expectedPath || dispatch.method !== "POST" || dispatch.task_id !== episode.task_id || dispatch.builder_agent_id !== enrollment.builder_agent_id || !Number.isSafeInteger(dispatch.generation) || dispatch.generation < 1 || (episode.generation !== undefined && dispatch.generation !== episode.generation) || !dispatch.body || Array.isArray(dispatch.body) || typeof dispatch.body !== "object") throw new Error("repair dispatch identity mismatch");
      if (dispatch.kind === "external" && (dispatch.body.taskId !== episode.task_id || dispatch.body.companyAgentId !== enrollment.builder_agent_id || typeof dispatch.body.externalRunId !== "string" || !new RegExp(`^world-repair:${episode.id}:${dispatch.generation}:attempt:[1-9][0-9]*$`).test(dispatch.body.externalRunId))) throw new Error("repair external dispatch body identity mismatch");
      try { await dispatchRequest(config, dispatch.path, { body: dispatch.body }); results.push({ episode_id: episode.id, operation: "dispatch", status: "requested" }); }
      catch (error) { if ([409, 429].includes(error.status)) { results.push({ episode_id: episode.id, operation: "dispatch", status: "awaiting_admission" }); continue; } throw error; }

    }
  }
  return results;
}
export async function watchRepairs(config, dependencies = {}) {
  const controller = dependencies.controller || new AbortController();
  const stop = () => controller.abort();
  process.once("SIGTERM", stop); process.once("SIGINT", stop);
  try {
    while (!controller.signal.aborted) {
      try { const results = await drainRepairOnce(config, dependencies); for (const result of results) process.stdout.write(`${JSON.stringify(result)}\n`); }
      catch (error) { process.stderr.write(`world repair worker: ${error.message}\n`); }
      if (controller.signal.aborted) break;
      await new Promise((done) => { const finish = () => { clearTimeout(timer); controller.signal.removeEventListener("abort", finish); done(); }; const timer = setTimeout(finish, config.intervalMs); controller.signal.addEventListener("abort", finish, { once: true }); });
    }
  } finally { process.removeListener("SIGTERM", stop); process.removeListener("SIGINT", stop); }
}
async function main() {
  const config = resolveRepairWorkerConfig();
  if (process.argv.includes("--config-check")) {
    process.stdout.write(`${JSON.stringify({ schema: "hsm.world_repair_worker.config.v1", company_id: config.companyId, workspace_id: config.workspaceId, ledger_path: config.ledgerPath })}\n`);
    return;
  }
  const identity = createWorkerIdentity({ config, call: executorCall });
  const dependencies = { dispatchRequest: async (cfg, path, options) => { const principalToken = await identity.accessToken(); if (!principalToken) throw new Error("executor enrollment revoked"); return dispatchRepairRequest(cfg, path, { ...options, principalToken }); }, request: async (cfg, path, options = {}) => { const standing = await identity.ensure(); if (standing.state !== "enrolled") throw new Error("executor enrollment pending"); const principalToken = await identity.accessToken(); if (!principalToken) throw new Error("executor enrollment revoked"); return apiRequest(cfg, path, { ...options, principalToken }); } };
  if (process.argv.includes("--once")) process.stdout.write(`${JSON.stringify(await drainRepairOnce(config, dependencies))}\n`);
  else await watchRepairs(config, dependencies);
}
if (resolve(process.argv[1] || "") === fileURLToPath(import.meta.url)) main().catch((error) => { process.stderr.write(`world repair worker: ${error.message}\n`); process.exitCode = 1; });

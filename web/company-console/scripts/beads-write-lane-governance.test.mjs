// Governed beads write lane — behavior + contract tests.
//
// The beads ledger is authoritative work state. These tests pin the write-lane
// contract: the acting identity comes only from the authenticated principal
// session, payload-supplied identities are rejected (forged-actor regression),
// and mutations fail closed when the session or the governance receipt is
// unavailable.
//
// Run: node --disable-warning=ExperimentalWarning --experimental-strip-types --test scripts/beads-write-lane-governance.test.mjs

import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import {
  PRINCIPAL_COMPANY_COOKIE,
  PRINCIPAL_COOKIE,
  beadsMutationReceipt,
  failingGateNames,
  forbiddenIdentityKey,
  parseCookieHeader,
  principalSessionFromCookies,
  resolveBeadsPrincipal,
} from "../app/lib/beads-governance.ts";

const root = resolve(import.meta.dirname, "..");
const routeSource = readFileSync(resolve(root, "app/api/beads-viewer/route.ts"), "utf8");

const COMPANY = "0f0e0d0c-0b0a-0908-0706-050403020100";
const COOKIES = `${PRINCIPAL_COOKIE}=tok-123; ${PRINCIPAL_COMPANY_COOKIE}=${COMPANY}`;

// ── Forged-actor regression ──────────────────────────────────────────────────

test("payload-supplied identities are rejected, not silently ignored", () => {
  assert.equal(forbiddenIdentityKey({ action: "close", id: "hsm-x", actor: "root" }), "actor");
  assert.equal(forbiddenIdentityKey({ action: "close", principal: "root" }), "principal");
  assert.equal(forbiddenIdentityKey({ action: "close", created_by: "root" }), "created_by");
  assert.equal(forbiddenIdentityKey({ action: "close", acting_as: "root" }), "acting_as");
  // Even a null/empty claim is a claim — presence alone is rejected.
  assert.equal(forbiddenIdentityKey({ action: "close", actor: null }), "actor");
  assert.equal(forbiddenIdentityKey({ action: "close", id: "hsm-x" }), null);
});

test("route source no longer reads an actor out of the payload", () => {
  assert.doesNotMatch(routeSource, /actionString\(payload,\s*"actor"/);
  assert.doesNotMatch(routeSource, /"company-os"/);
  assert.match(routeSource, /forbiddenIdentityKey\(payload\)/);
});

test("every Console Beads mutation executes through the governed project wrapper", () => {
  const builder = routeSource.slice(
    routeSource.indexOf("function buildBeadsAction"),
    routeSource.indexOf("function actionString", routeSource.indexOf("function buildBeadsAction") + 1),
  );
  assert.match(routeSource, /scripts[\\/]br-governed\.mjs/);
  assert.match(builder, /command:\s*process\.execPath/);
  assert.doesNotMatch(builder, /command:\s*"br"/);
});

test("Console Doctor uses corrected dependency and ranking semantics", () => {
  const builder = routeSource.slice(
    routeSource.indexOf("function buildBeadsAction"),
    routeSource.indexOf("function actionString", routeSource.indexOf("function buildBeadsAction") + 1),
  );
  assert.match(builder, /verify-beads-ranking-consistency\.mjs/);
  assert.match(builder, /case "doctor":\s*return rankingDoctor\(\)/);
});

// ── Principal session resolution (fail closed) ───────────────────────────────

test("cookie parsing extracts the principal session and rejects malformed ids", () => {
  const parsed = parseCookieHeader(COOKIES);
  assert.equal(parsed[PRINCIPAL_COOKIE], "tok-123");
  assert.deepEqual(principalSessionFromCookies(COOKIES), { token: "tok-123", companyId: COMPANY });

  assert.equal(principalSessionFromCookies(null), null);
  assert.equal(principalSessionFromCookies(`${PRINCIPAL_COOKIE}=tok-123`), null);
  assert.equal(
    principalSessionFromCookies(`${PRINCIPAL_COOKIE}=tok; ${PRINCIPAL_COMPANY_COOKIE}=../escape`),
    null,
  );
});

test("no session cookie fails closed with 401 and never calls the validator", async () => {
  let called = false;
  const resolved = await resolveBeadsPrincipal(null, async () => {
    called = true;
    return { ok: true, principal: "p" };
  });
  assert.equal(resolved.ok, false);
  assert.equal(resolved.status, 401);
  assert.equal(called, false);
});

test("upstream rejection and unavailability fail closed with explicit statuses", async () => {
  const rejected = await resolveBeadsPrincipal(COOKIES, async () => ({ ok: false, status: 403, error: "revoked" }));
  assert.deepEqual(rejected, { ok: false, status: 403, error: "revoked" });

  const unavailable = await resolveBeadsPrincipal(COOKIES, async () => {
    throw new Error("connect ECONNREFUSED");
  });
  assert.equal(unavailable.ok, false);
  assert.equal(unavailable.status, 503);

  const invalid = await resolveBeadsPrincipal(COOKIES, async () => ({ ok: true, principal: "   " }));
  assert.equal(invalid.ok, false);
  assert.equal(invalid.status, 502);
});

test("a valid session resolves to the upstream-authenticated principal", async () => {
  const resolved = await resolveBeadsPrincipal(COOKIES, async (session) => {
    assert.equal(session.token, "tok-123");
    assert.equal(session.companyId, COMPANY);
    return { ok: true, principal: "ops@example" };
  });
  assert.deepEqual(resolved, { ok: true, principal: "ops@example", companyId: COMPANY, token: "tok-123" });
});

// ── Mutation receipts ────────────────────────────────────────────────────────

test("mutation receipts carry principal, action, bead id, and bounded args", () => {
  const longArg = "x".repeat(500);
  const receipt = beadsMutationReceipt("ops@example", "close", "br", ["close", "hsm-x", "--reason", longArg], "hsm-x");
  assert.equal(receipt.actor, "ops@example");
  assert.equal(receipt.action, "beads_console_mutation");
  assert.equal(receipt.subject_type, "bead");
  assert.equal(receipt.subject_id, "hsm-x");
  assert.equal(receipt.payload.beads_action, "close");
  assert.equal(receipt.payload.args_truncated, true);
  assert.ok(receipt.payload.args.every((arg) => arg.length <= 201));

  const idless = beadsMutationReceipt("ops@example", "doctor", "br", ["doctor"], null);
  assert.equal(idless.subject_id, "doctor");
  assert.equal(idless.payload.args_truncated, false);
});

// ── Close checks gates, not notes ────────────────────────────────────────────

test("failingGateNames applies latest-verdict-per-gate semantics", () => {
  // A later pass supersedes an earlier fail; a later fail supersedes a pass.
  assert.deepEqual(
    failingGateNames([
      { gate: "security_review", passed: false },
      { gate: "security_review", passed: true },
      { gate: "broad_suite", passed: true },
      { gate: "broad_suite", passed: false },
    ]),
    ["broad_suite"],
  );
  // No gates recorded → nothing blocks.
  assert.deepEqual(failingGateNames([]), []);
  assert.deepEqual(failingGateNames(undefined), []);
  // Malformed entries are ignored, non-true verdicts fail closed.
  assert.deepEqual(failingGateNames([{ gate: "x", passed: "yes" }, null, { passed: true }]), ["x"]);
});

test("route records every close gate failure through the durable outbox", () => {
  const post = routeSource.slice(routeSource.indexOf("export async function POST"));
  const gateCheck = post.indexOf("failingGateNames(");
  const receipt = post.indexOf("persistMutationReceipt(");
  const begin = post.indexOf("beginOutbox(");
  const refusal = post.indexOf('classification: "gate_failed"');
  const mutation = post.indexOf("runBeadsAction(");
  assert.ok(gateCheck >= 0 && gateCheck < receipt, "gate check must precede the mutation receipt");
  assert.ok(receipt < begin && begin < refusal && refusal < mutation, "gate refusal must be journaled before br could run");
  assert.doesNotMatch(post, /spec\.action === "close" && !actionBool\(payload, "force"\)/);
  assert.match(post, /classification: "gate_failed"/);
  assert.match(post, /close blocked by failing gates/);
  assert.match(post, /gate ledger unreadable/);
});

// ── Route ordering contract: gate → session → receipt → mutation ─────────────

test("POST enforces operator gate, principal resolution, and receipt before br runs", () => {
  const post = routeSource.slice(routeSource.indexOf("export async function POST"));
  const gate = post.indexOf("verifyOperatorToken(request)");
  const broker = post.indexOf("resolveCompanyPrincipalSession(request)");
  const session = post.indexOf("resolveBeadsPrincipalSession(");
  const receipt = post.indexOf("persistMutationReceipt(");
  const prepare = post.indexOf("prepareOutbox(");
  const begin = post.indexOf("beginOutbox(");
  const mutation = post.indexOf("runBeadsAction(");
  assert.ok(gate >= 0 && broker > gate && session > broker, "operator gate must precede brokered principal resolution");
  assert.ok(receipt > session, "receipt must follow principal resolution");
  assert.ok(prepare > receipt && begin > prepare && mutation > begin, "br must follow receipt, durable intent, and execution-attempt creation");
  assert.match(post, /mutation refused: governance receipt could not be written/);
  assert.match(post, /reconcile the durable attempt before any retry/);
  assert.match(post, /idempotent_replay: true/);
  assert.match(post, /close also requires its successful correlated run_id/);
  assert.match(post, /principal: resolved\.principal/);
});

import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { seal, step } from "../receipts.mjs";
import { sha256, verifyReceipts } from "../../../scripts/receipt-verify.mjs";

const ROOT = resolve(import.meta.dirname, "..", "..", "..");
const schema = JSON.parse(readFileSync(join(ROOT, "schemas", "receipt.v1.json"), "utf8"));

const OWNER = { id: "acme:user:owner", kind: "person" };
const AGENT = { id: "acme:user:owner+ops-agent", kind: "agent" };
const CI = { id: "github:repo:123456", kind: "workflow" };
const REQUEST = '{"to":"client@example.com","subject":"Relance facture 1042"}';
const EXTERNAL = { action: "email.send", external: "true" };

// Events shaped as a Board watcher gets them, numbered in the order they are made.
function events() {
  let cursor = 0;
  const event = (type, task, actor, payload = {}, labels = EXTERNAL) => {
    cursor += 1;
    const createdAt = `2026-12-01T14:00:${String(cursor).padStart(2, "0")}.000Z`;
    return {
      type,
      cursor: String(cursor),
      createdAt,
      actor,
      payload: { id: task, ...payload },
      message: { id: task, channel: "ops", labels },
    };
  };
  return {
    created: (task, labels) => event("task.created", task, OWNER, {}, labels),
    blocked: (task, reason = REQUEST, kind = "awaiting_approval") =>
      event("task.blocked", task, AGENT, { kind, reason }),
    unblocked: (task, actor = OWNER) => event("task.unblocked", task, actor),
    completed: (task, result = REQUEST, labels) =>
      event("task.completed", task, AGENT, { result }, labels),
    failed: (task, reason) => event("task.failed", task, AGENT, { reason }),
    canceled: (task) => event("task.canceled", task, OWNER, { reason: "not this week" }),
  };
}

// What the watcher does with a feed, without its database: one state per task, one chain.
function receiptsOf(feed) {
  const states = new Map();
  const chain = [];
  for (const event of feed) {
    const { state, receipt } = step(states.get(event.payload.id) ?? null, event);
    if (state) states.set(event.payload.id, state);
    else states.delete(event.payload.id);
    if (receipt) chain.push(seal(chain.at(-1) ?? null, "acme", receipt));
  }
  return chain;
}
const codes = (receipts) => verifyReceipts(receipts).problems.map((problem) => problem.code);

test("a request a person approved, run as approved, verifies", () => {
  const e = events();
  const [receipt, ...rest] = receiptsOf([
    e.created("1"),
    e.blocked("1"),
    e.unblocked("1"),
    e.completed("1"),
  ]);

  assert.deepEqual(rest, [], "one task that ends once leaves one receipt");
  assert.deepEqual(
    Object.keys(receipt).sort(),
    [...schema.required].sort(),
    "exactly the schema fields",
  );
  assert.equal(receipt.outcome, "executed");
  assert.equal(receipt.actor, "agent:acme:user:owner+ops-agent");
  assert.deepEqual(receipt.approval, {
    by: "human:acme:user:owner",
    at: "2026-12-01T14:00:03.000Z",
    request: sha256(REQUEST),
  });
  assert.deepEqual(codes([receipt]), []);
});

test("a canceled hold is a refusal, chained after the receipt before it", () => {
  const e = events();
  const [first, refusal] = receiptsOf([
    e.created("1"),
    e.blocked("1"),
    e.unblocked("1"),
    e.completed("1"),
    e.created("2"),
    e.blocked("2"),
    e.canceled("2"),
  ]);

  assert.equal(refusal.outcome, "refused");
  assert.equal(refusal.approval, null);
  assert.equal(
    refusal.actor,
    "agent:acme:user:owner+ops-agent",
    "the one who asked, not the one who refused",
  );
  assert.equal(refusal.request, sha256(REQUEST));
  assert.deepEqual([refusal.seq, refusal.prev], [2, first.hash]);
  assert.deepEqual(codes([first, refusal]), []);
});

test("a task canceled before it asked for anything leaves no receipt", () => {
  const e = events();
  assert.deepEqual(receiptsOf([e.created("1"), e.canceled("1")]), []);
});

test("running something other than what was approved fails verification", () => {
  const e = events();
  const receipts = receiptsOf([
    e.created("1"),
    e.blocked("1"),
    e.unblocked("1"),
    e.completed("1", REQUEST.replace("client@", "someone-else@")),
  ]);
  assert.deepEqual(codes(receipts), ["approval_request_mismatch"]);
});

test("an external action nobody was asked about fails verification", () => {
  const e = events();
  assert.deepEqual(codes(receiptsOf([e.created("1"), e.completed("1")])), ["approval_missing"]);
});

test("a hold lifted by an agent or a workflow is not a person's approval", () => {
  for (const actor of [AGENT, CI]) {
    const e = events();
    const receipts = receiptsOf([
      e.created("1"),
      e.blocked("1"),
      e.unblocked("1", actor),
      e.completed("1"),
    ]);
    assert.deepEqual(codes(receipts), ["approver_not_human"], `lifted by ${actor.id}`);
  }
});

test("an approval covers only the hold it lifted", () => {
  const e = events();
  const changed = REQUEST.replace("1042", "2077");
  const receipts = receiptsOf([
    e.created("1"),
    e.blocked("1"),
    e.unblocked("1"),
    e.blocked("1", changed),
    e.completed("1", changed),
  ]);
  assert.deepEqual(codes(receipts), ["approval_missing"], "the second request was never approved");
});

test("a hold for another reason voids the request before it", () => {
  const e = events();
  const receipts = receiptsOf([
    e.created("1"),
    e.blocked("1"),
    e.blocked("1", "the root was edited", "edited"),
    e.unblocked("1"),
    e.completed("1"),
  ]);
  assert.deepEqual(
    codes(receipts),
    ["approval_missing"],
    "lifting the edit hold approves no request",
  );
});

test("a task stays external after its labels are changed", () => {
  const e = events();
  const [receipt] = receiptsOf([
    e.created("1"),
    e.completed("1", REQUEST, { action: "note.write" }),
  ]);
  assert.equal(receipt.external, true);
  assert.equal(receipt.action, "email.send");
});

test("a task with no labels is an internal action that needs no approval", () => {
  const e = events();
  const receipts = receiptsOf([e.created("1", {}), e.completed("1")]);
  assert.deepEqual([receipts[0].action, receipts[0].external], ["task.run", false]);
  assert.deepEqual(codes(receipts), []);
});

test("an approved request that fails leaves a failed receipt for that request", () => {
  const e = events();
  const [receipt] = receiptsOf([
    e.created("1"),
    e.blocked("1"),
    e.unblocked("1"),
    e.failed("1", "smtp timeout"),
  ]);
  assert.equal(receipt.outcome, "failed");
  assert.equal(receipt.request, sha256(REQUEST));
  assert.deepEqual(codes([receipt]), []);
});

test("a failed task that is reopened asks again", () => {
  const e = events();
  const receipts = receiptsOf([
    e.created("1"),
    e.blocked("1"),
    e.unblocked("1"),
    e.failed("1", "smtp timeout"),
    e.completed("1"),
  ]);
  assert.deepEqual(
    receipts.map((receipt) => receipt.outcome),
    ["failed", "executed"],
  );
  assert.deepEqual(
    codes(receipts),
    ["approval_missing"],
    "the first approval does not carry over to the retry",
  );
});

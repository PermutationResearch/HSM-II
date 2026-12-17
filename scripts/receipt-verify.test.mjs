import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { canonical, receiptHash, sha256, verifyReceipts } from "./receipt-verify.mjs";

const ROOT = resolve(import.meta.dirname, "..");
const VERIFIER = join(ROOT, "scripts", "receipt-verify.mjs");
const schema = JSON.parse(readFileSync(join(ROOT, "schemas", "receipt.v1.json"), "utf8"));

const hashOf = (value) => sha256(canonical(value));
const sealed = (receipt) => ({ ...receipt, hash: receiptHash(receipt) });

// Builds a valid chain the way a producer would: each receipt links to the one before it.
function chain(system, tenant, entries) {
  let prev = null;
  return entries.map((entry, i) => {
    const request = hashOf(entry.args);
    const receipt = sealed({
      schema: "receipt.v1",
      id: `${system}:${i + 1}`,
      system,
      tenant,
      seq: i + 1,
      prev,
      at: entry.at,
      actor: entry.actor,
      action: entry.action,
      external: entry.external,
      request,
      approval: entry.approver ? { by: entry.approver, at: entry.approvedAt, request } : null,
      outcome: entry.outcome,
      evidence: [hashOf({ result: entry.outcome, args: entry.args })],
    });
    prev = receipt.hash;
    return receipt;
  });
}

const mailops = () =>
  chain("mailops", "gestion-velora", [
    {
      action: "inbox.triage",
      external: false,
      actor: "agent:operations-manager",
      outcome: "executed",
      at: "2026-12-01T14:00:00Z",
      args: { message_id: "m-1" },
    },
    {
      action: "email.send",
      external: true,
      actor: "agent:operations-manager",
      outcome: "executed",
      at: "2026-12-01T14:03:00Z",
      args: { message_id: "m-1", to: "client@example.test", body: "Réponse approuvée" },
      approver: "human:operator",
      approvedAt: "2026-12-01T14:01:10Z",
    },
    {
      action: "email.send",
      external: true,
      actor: "agent:operations-manager",
      outcome: "refused",
      at: "2026-12-01T14:05:00Z",
      args: { message_id: "m-2", to: "other@example.test", body: "Draft" },
    },
  ]);
const hearth = () =>
  chain("hearth", "team-a", [
    {
      action: "machine.start",
      external: false,
      actor: "human:alice",
      outcome: "executed",
      at: "2026-12-01T13:59:00Z",
      args: { machine_id: "vm-1" },
    },
  ]);
const codes = (result) => result.problems.map((p) => p.code);

test("the receipts this test builds carry exactly the schema fields", () => {
  for (const receipt of [...mailops(), ...hearth()]) {
    assert.deepEqual(Object.keys(receipt).sort(), [...schema.required].sort());
  }
});

test("canonical JSON matches the RFC 8785 sample, so every language hashes the same bytes", () => {
  // RFC 8785 section 3.2.4. "U+" stands for a JSON backslash-u escape, spelled out so editors cannot unescape it.
  const escaped = (text) => text.replaceAll("U+", String.fromCharCode(92) + "u");
  const input = JSON.parse(
    escaped(
      String.raw`{"numbers":[333333333.33333329,1E30,4.50,2e-3,0.000000000000000000000000001],"string":"U+20ac$U+000FU+000aA'U+0042U+0022U+005c\\\"\/","literals":[null,true,false]}`,
    ),
  );
  assert.equal(
    canonical(input),
    escaped(
      String.raw`{"literals":[null,true,false],"numbers":[333333333.3333333,1e+30,4.5,0.002,1e-27],"string":"€$U+000f\nA'B\"\\\\\"/"}`,
    ),
  );
});

test("valid chains from two systems verify, interleaved", () => {
  const [a, b, c] = mailops();
  const result = verifyReceipts([a, ...hearth(), b, c]);
  assert.deepEqual(result.problems, []);
  assert.equal(result.chains, 2);
});

test("a receipt edited after it was hashed fails", () => {
  const receipts = mailops();
  receipts[0] = { ...receipts[0], outcome: "failed" };
  assert.deepEqual(codes(verifyReceipts(receipts)), ["hash_mismatch"]);
});

test("a receipt rewritten with a fresh hash breaks the next link", () => {
  const receipts = mailops();
  receipts[1] = sealed({ ...receipts[1], hash: undefined, at: "2026-12-01T14:04:00Z" });
  assert.deepEqual(codes(verifyReceipts(receipts)), ["prev_mismatch"]);
});

test("a removed receipt leaves a gap", () => {
  const [a, , c] = mailops();
  assert.deepEqual(codes(verifyReceipts([a, c])), ["seq_gap", "prev_mismatch"]);
});

test("an external action needs a human approval of that exact request, given before it ran", async (t) => {
  const cases = {
    approval_missing: (r) => ({ ...r, approval: null }),
    approver_not_human: (r) => ({
      ...r,
      approval: { ...r.approval, by: "agent:operations-manager" },
    }),
    self_approved: (r) => ({ ...r, actor: "human:operator" }),
    approval_request_mismatch: (r) => ({
      ...r,
      approval: { ...r.approval, request: hashOf({ other: true }) },
    }),
    approved_after_action: (r) => ({
      ...r,
      approval: { ...r.approval, at: "2026-12-01T14:03:01Z" },
    }),
  };
  for (const [code, change] of Object.entries(cases)) {
    await t.test(code, () => {
      const [first, approved] = mailops();
      const { hash, ...body } = change(approved);
      assert.deepEqual(codes(verifyReceipts([first, sealed(body)])), [code]);
    });
  }
});

// Rebuilds a chain from edited receipts the way someone rewriting the file would.
const rehashed = (receipts) => {
  let prev = null;
  return receipts.map(({ hash, ...body }, i) => {
    const receipt = sealed({ ...body, seq: i + 1, prev });
    prev = receipt.hash;
    return receipt;
  });
};

test("a date that is not a real instant is a malformed field, not an early approval", async (t) => {
  for (const at of [
    "2027-99-99T99:99:99Z",
    "2026-02-30T00:00:00Z",
    "2026-12-01T24:00:00Z",
    "2026-12-01T14:01:60Z",
  ]) {
    await t.test(at, () => {
      const [first, approved] = mailops();
      const { hash, ...body } = approved;
      assert.deepEqual(
        verifyReceipts([
          first,
          sealed({ ...body, approval: { ...body.approval, at } }),
        ]).problems.map((p) => [p.code, p.detail]),
        [["invalid_field", "approval"]],
      );
      assert.deepEqual(
        verifyReceipts([sealed({ ...first, hash: undefined, at })]).problems.map((p) => [
          p.code,
          p.detail,
        ]),
        [["invalid_field", "at"]],
      );
    });
  }
});

test("an approval is compared to the nanosecond", () => {
  const [first, approved] = mailops();
  const { hash, ...body } = approved;
  const at = (approvalAt, actionAt) =>
    codes(
      verifyReceipts([
        first,
        sealed({ ...body, at: actionAt, approval: { ...body.approval, at: approvalAt } }),
      ]),
    );
  assert.deepEqual(at("2026-12-01T14:03:00.000000002Z", "2026-12-01T14:03:00.000000001Z"), [
    "approved_after_action",
  ]);
  assert.deepEqual(at("2026-12-01T14:03:00.000000001Z", "2026-12-01T14:03:00.000000001Z"), []);
});

test("the actor cannot approve itself under another kind or spelling", () => {
  const [first, approved] = mailops();
  const { hash, ...body } = approved;
  for (const by of ["human:operations-manager", "human:Operations-Manager "]) {
    assert.deepEqual(
      codes(verifyReceipts([first, sealed({ ...body, approval: { ...body.approval, by } })])),
      ["self_approved"],
      by,
    );
  }
});

test("one approval covers one executed action; a retry after a failure may reuse it", () => {
  const [first, approved] = mailops();
  const again = (outcome) =>
    rehashed([first, { ...approved, outcome }, { ...approved, id: "mailops:2b" }]);
  assert.deepEqual(codes(verifyReceipts(again("executed"))), ["approval_reused"]);
  assert.deepEqual(codes(verifyReceipts(again("failed"))), []);
});

test("two receipts in one chain cannot share an id", () => {
  const [first, , refused] = mailops();
  assert.deepEqual(codes(verifyReceipts(rehashed([first, { ...refused, id: first.id }]))), [
    "duplicate_id",
  ]);
});

test("a field of the wrong type or outside the schema is malformed, and never crashes the run", () => {
  const [first, approved] = mailops();
  const { hash, ...body } = approved;
  const field = (change) =>
    verifyReceipts([first, sealed(change(body))]).problems.map((p) => [p.code, p.detail]);
  assert.deepEqual(
    field((r) => ({ ...r, approval: { ...r.approval, by: ["human:operator"] } })),
    [["invalid_field", "approval"]],
  );
  assert.deepEqual(
    field((r) => ({ ...r, approval: { ...r.approval, note: "x" } })),
    [["invalid_field", "approval"]],
  );
  assert.deepEqual(
    field((r) => ({ ...r, evidence: [[r.request]] })),
    [["invalid_field", "evidence"]],
  );
  assert.deepEqual(
    field((r) => ({ ...r, extra: true })),
    [["invalid_field", "extra"]],
  );
  assert.deepEqual(codes(verifyReceipts([[first]])), ["invalid_field"]);
});

test("a kept head catches a log that was rewritten or cut short, which the three rules cannot", () => {
  const honest = mailops();
  const heads = verifyReceipts(honest).heads;
  assert.deepEqual(heads, { "mailops/gestion-velora": { seq: 3, hash: honest[2].hash } });
  assert.deepEqual(verifyReceipts(honest, { heads }).problems, []);

  const rewritten = rehashed(
    honest.map((r, i) => (i === 1 ? { ...r, action: "wire.transfer" } : r)),
  );
  assert.deepEqual(
    verifyReceipts(rewritten).problems,
    [],
    "unsigned receipts: a full rewrite passes without a kept head",
  );
  assert.deepEqual(codes(verifyReceipts(rewritten, { heads })), ["head_missing"]);
  assert.deepEqual(codes(verifyReceipts(honest.slice(0, 2), { heads })), ["head_missing"]);
  assert.deepEqual(codes(verifyReceipts([], { heads })), ["head_missing"]);

  const grown = rehashed([...honest, { ...honest[2], id: "mailops:4" }]);
  assert.deepEqual(
    verifyReceipts(grown, { heads }).problems,
    [],
    "a log that only grew still contains the kept head",
  );
});

test("the command line prints each chain head and checks the ones passed back with --head", () => {
  const dir = mkdtempSync(join(tmpdir(), "receipt-verify-"));
  try {
    const path = join(dir, "log.jsonl");
    const write = (receipts) =>
      writeFileSync(path, receipts.map((r) => JSON.stringify(r)).join("\n") + "\n");
    const run = (...args) =>
      spawnSync(process.execPath, [VERIFIER, path, ...args], { encoding: "utf8" });
    const honest = mailops();
    write(honest);
    const head = /^head (.+)$/m.exec(run().stdout)[1];
    assert.equal(head, `mailops/gestion-velora=3:${honest[2].hash}`);
    assert.equal(run("--head", head).status, 0);

    write(honest.slice(0, 2));
    const cut = run("--head", head);
    assert.equal(cut.status, 1, cut.stdout + cut.stderr);
    assert.match(
      cut.stdout,
      /^FAIL log: head_missing: mailops\/gestion-velora: no receipt with seq 3/m,
    );
    assert.equal(run("--head", "not-a-head").status, 2);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("the command line exits 0 for a valid log and 1 with the reason for a tampered one", () => {
  const dir = mkdtempSync(join(tmpdir(), "receipt-verify-"));
  try {
    const write = (name, receipts) => {
      const path = join(dir, name);
      writeFileSync(path, receipts.map((r) => JSON.stringify(r)).join("\n") + "\n");
      return path;
    };
    const run = (path) => spawnSync(process.execPath, [VERIFIER, path], { encoding: "utf8" });

    const good = run(write("good.jsonl", mailops()));
    assert.equal(good.status, 0, good.stdout + good.stderr);
    assert.match(good.stdout, /^ok: 3 receipts, 1 chains, 0 problems$/m);

    const [a, , c] = mailops();
    const bad = run(write("bad.jsonl", [a, c]));
    assert.equal(bad.status, 1, bad.stdout + bad.stderr);
    assert.match(bad.stdout, /FAIL line 2 \(mailops:3\): seq_gap/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

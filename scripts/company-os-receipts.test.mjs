import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { HIDDEN_ROWS, parseRows, SQL, toReceipts } from "./company-os-receipts.mjs";
import { sha256, verifyReceipts } from "./receipt-verify.mjs";

const ROOT = resolve(import.meta.dirname, "..");
const EXPORTER = join(ROOT, "scripts", "company-os-receipts.mjs");
const schema = JSON.parse(readFileSync(join(ROOT, "schemas", "receipt.v1.json"), "utf8"));
const COMPANY = "11111111-1111-4111-8111-111111111111";
const REVIEWED = sha256("review batch payload");
const SIGNED = sha256("policy input the owner signed");

// A ledger row shaped the way the exporter's SQL returns it.
function row(n, ledger, extra = {}) {
  return {
    ledger: {
      id: `00000000-0000-4000-8000-00000000000${n}`,
      company_id: COMPANY,
      actor: "ops-agent",
      action: "task_update",
      subject_type: "task",
      subject_id: `task-${n}`,
      payload: { field: n, governance: { auth_mode: "principal_token" } },
      // Company OS writes every governed receipt with origin 'system'.
      origin: "system",
      family: "governance",
      created_at: `2026-12-01T14:0${n}:00.000000Z`,
      ...ledger,
    },
    journal_entry_hash: sha256(`journal entry ${n}`),
    actor_kind: "agent",
    effect: null,
    review: null,
    ...extra,
  };
}

const ledger = () => [
  row(1, {}),
  row(2, { actor: "Owner", action: "agent_suspension_lift" }, { actor_kind: "human" }),
  row(3, { action: "company_mutation_refused" }),
  row(
    4,
    {
      actor: "review_delivery_connector",
      action: "review_delivery_connector_receipt",
      family: "review_delivery",
    },
    {
      actor_kind: "service",
      review: {
        request: REVIEWED,
        approval: {
          by: "reviewer@example.test",
          at: "2026-12-01T14:03:30.000000Z",
          request: REVIEWED,
        },
      },
    },
  ),
  row(
    5,
    { action: "extension_effect_committed" },
    {
      effect: {
        class: "communication_effect",
        state: "committed",
        request: `sha256:${SIGNED.toUpperCase()}`,
        approval: { by: "Owner", at: "2026-12-01T14:04:10.000000Z", request: `sha256:${SIGNED}` },
      },
    },
  ),
  row(
    6,
    { action: "extension_effect_prepared" },
    {
      effect: {
        class: "communication_effect",
        state: "prepared",
        request: `sha256:${SIGNED}`,
        approval: null,
      },
    },
  ),
];
const codes = (receipts) => verifyReceipts(receipts).problems.map((p) => p.code);

test("exported receipts verify and carry exactly the schema fields", () => {
  const receipts = toReceipts(ledger());
  assert.deepEqual(verifyReceipts(receipts).problems, []);
  for (const receipt of receipts)
    assert.deepEqual(Object.keys(receipt).sort(), [...schema.required].sort());
});

test("actors, effects and refusals follow Company OS classifications", () => {
  const receipts = toReceipts(ledger());
  assert.deepEqual(
    receipts.map((r) => r.actor),
    [
      "agent:ops-agent",
      "human:Owner",
      "agent:ops-agent",
      "service:review_delivery_connector",
      "agent:ops-agent",
      "agent:ops-agent",
    ],
    "the actor's kind comes from who acted, not from the row's origin, which is always 'system'",
  );
  assert.deepEqual(
    receipts.map((r) => r.external),
    [false, false, false, true, true, false],
    "only a review delivery and a committed leaving effect are external",
  );
  assert.deepEqual(
    receipts.map((r) => r.outcome),
    ["executed", "executed", "refused", "executed", "executed", "executed"],
  );
  assert.equal(
    receipts[4].request,
    SIGNED,
    "sha256:-prefixed, upper-case digests become plain lower-case hex",
  );
  assert.deepEqual(receipts[4].approval, {
    by: "human:Owner",
    at: "2026-12-01T14:04:10.000000Z",
    request: SIGNED,
  });
  assert.equal(
    receipts[0].evidence[1],
    sha256("journal entry 1"),
    "evidence anchors each receipt to Company OS's own journal",
  );
});

test("an external action without a human approval of that request fails verification", async (t) => {
  const cases = {
    "review delivery with no approval row": (rows) => {
      rows[3].review.approval = null;
    },
    "review delivery whose batch row is missing": (rows) => {
      rows[3].review = null;
    },
    "committed effect with no approval": (rows) => {
      rows[4].effect.approval = null;
    },
    "approval of a different policy input": (rows) => {
      rows[4].effect.approval.request = sha256("something else");
    },
  };
  for (const [name, change] of Object.entries(cases)) {
    await t.test(name, () => {
      const rows = ledger();
      change(rows);
      assert.equal(codes(toReceipts(rows)).length, 1, name);
      assert.match(codes(toReceipts(rows))[0], /^approval_(missing|request_mismatch)$/);
    });
  }
});

test("a later export keeps every earlier receipt byte for byte", () => {
  const rows = ledger();
  assert.deepEqual(toReceipts(rows).slice(0, 3), toReceipts(rows.slice(0, 3)));
});

test("a company with hidden sealed rows is refused, not exported short", () => {
  assert.throws(() => parseRows(`\n${HIDDEN_ROWS}\n`), /hidden/);
  assert.equal(
    parseRows(`\n${JSON.stringify(row(1, {}))}\n`).length,
    1,
    "the empty tenant-context line is ignored",
  );
});

test("the command line runs one read-only psql call for the company and prints a verifiable log", () => {
  const dir = mkdtempSync(join(tmpdir(), "company-os-receipts-"));
  try {
    const fakePsql = join(dir, "psql");
    // Real psql reads -f - through EOF. An early exit races the exporter's pipe write.
    writeFileSync(
      fakePsql,
      '#!/bin/sh\nset -e\ncat >> "$FAKE_PSQL_QUERY"\nprintf "%s\\n" "$PGOPTIONS" "$@" > "$FAKE_PSQL_LOG"\ncat "$FAKE_PSQL_OUTPUT"\n',
    );
    chmodSync(fakePsql, 0o755);
    const run = (output) => {
      writeFileSync(join(dir, "out.txt"), output);
      const query = join(dir, "query.sql");
      writeFileSync(query, "");
      const result = spawnSync(
        process.execPath,
        [EXPORTER, "--company", COMPANY, "--database-url", "postgres://example.invalid/db"],
        {
          encoding: "utf8",
          env: {
            ...process.env,
            HSM_PSQL: fakePsql,
            FAKE_PSQL_QUERY: query,
            FAKE_PSQL_LOG: join(dir, "log.txt"),
            FAKE_PSQL_OUTPUT: join(dir, "out.txt"),
          },
        },
      );
      assert.equal(readFileSync(query, "utf8"), SQL, "psql must receive the complete query once");
      return result;
    };

    const good = run(
      `\n${ledger()
        .map((r) => JSON.stringify(r))
        .join("\n")}\n`,
    );
    assert.equal(good.status, 0, good.stderr);
    const receipts = good.stdout
      .trim()
      .split("\n")
      .map((line) => JSON.parse(line));
    assert.deepEqual(verifyReceipts(receipts).problems, []);
    const log = readFileSync(join(dir, "log.txt"), "utf8");
    assert.match(log, /default_transaction_read_only=on/);
    assert.match(log, /\n-f\n-\n$/);
    assert.match(log, new RegExp(`company=${COMPANY}`));

    const hidden = run(`\n${HIDDEN_ROWS}\n`);
    assert.equal(hidden.status, 1);
    assert.match(hidden.stderr, /hidden from this role/);
    assert.equal(hidden.stdout, "");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

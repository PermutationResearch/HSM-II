import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..");
const SCRIPT = join(root, "scripts", "company-os-run-dump.mjs");
const RUN = "aa70d94a-919e-44f0-a41f-aa05b40f441e";
const COMPANY = "11111111-2222-3333-4444-555555555555";

// A psql stand-in: records its argv, stdin and PGOPTIONS for every call, answers
// the company lookup with HSM_TEST_COMPANY and the dump with HSM_TEST_DUMP.
function withFakePsql(run) {
  const dir = mkdtempSync(join(tmpdir(), "company-os-run-dump-"));
  const psql = join(dir, "psql");
  writeFileSync(
    psql,
    `#!/usr/bin/env node
const { appendFileSync, readFileSync } = require("node:fs");
const input = readFileSync(0, "utf8");
appendFileSync(process.env.HSM_TEST_CALLS, JSON.stringify({ argv: process.argv.slice(2), input, pgoptions: process.env.PGOPTIONS }) + "\\n");
process.stdout.write(input.includes("BEGIN READ ONLY") ? (process.env.HSM_TEST_DUMP || "") : (process.env.HSM_TEST_COMPANY || ""));
`,
  );
  chmodSync(psql, 0o755);
  try {
    run({ dir, psql, calls: join(dir, "calls.jsonl") });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function dump(args, env) {
  return spawnSync(process.execPath, [SCRIPT, ...args], {
    encoding: "utf8",
    env: { ...process.env, HSM_COMPANY_OS_DATABASE_URL: "postgres://fake/db", ...env },
  });
}

function recordedCalls(path) {
  try {
    return readFileSync(path, "utf8").trim().split("\n").filter(Boolean).map((line) => JSON.parse(line));
  } catch {
    return [];
  }
}

test("a malformed run id is refused before any query", () => {
  withFakePsql(({ psql, calls }) => {
    const result = dump(["not-a-uuid"], { HSM_PSQL: psql, HSM_TEST_CALLS: calls });
    assert.equal(result.status, 2, result.stderr);
    assert.match(result.stderr, /run_id must be a UUID/);
    assert.equal(recordedCalls(calls).length, 0, "psql must not run");
  });
});

test("the dump runs read-only with ids bound as psql variables", () => {
  withFakePsql(({ psql, calls }) => {
    const body = JSON.stringify({ schema: "hsm.company_os.run_dump.v1", run: { id: RUN, status: "success" } });
    const result = dump([RUN, "--json"], {
      HSM_PSQL: psql,
      HSM_TEST_CALLS: calls,
      HSM_TEST_COMPANY: `${COMPANY}\n`,
      HSM_TEST_DUMP: body,
    });
    assert.equal(result.status, 0, result.stderr);
    assert.equal(JSON.parse(result.stdout).run.id, RUN);
    const recorded = recordedCalls(calls);
    assert.equal(recorded.length, 2, "one company lookup, one dump");
    for (const call of recorded) {
      assert.match(call.pgoptions, /default_transaction_read_only=on/, "every query must be read-only");
      assert.ok(!call.input.includes(RUN), "the run id must be bound, never spliced into SQL");
      assert.ok(call.argv.includes(`run=${RUN}`), "the run id is passed as a psql variable");
    }
    assert.ok(recorded[1].argv.includes(`company=${COMPANY}`));
    assert.match(recorded[1].input, /BEGIN READ ONLY/);
    assert.match(recorded[1].input, /company_set_tenant_context/);
  });
});

test("an unknown run is an error, not an empty dump", () => {
  withFakePsql(({ psql, calls }) => {
    const result = dump([RUN], { HSM_PSQL: psql, HSM_TEST_CALLS: calls, HSM_TEST_COMPANY: "" });
    assert.equal(result.status, 1);
    assert.match(result.stderr, /not found/);
    assert.equal(result.stdout, "");
  });
});

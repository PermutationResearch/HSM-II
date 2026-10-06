import assert from "node:assert/strict";
import { chmodSync, mkdtempSync, readdirSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { readRenewedRunGrant, writeRunGrantFile } from "./run-grant-file.js";

const companyId = "083b7e62-ff0b-47aa-9c89-bf9e09ffd883";
const runId = "e32d7547-027f-47a4-8560-e3c6c3eb2615";

function grantDirectory(): string {
  return join(mkdtempSync(join(tmpdir(), "run-grant-file-")), "grants");
}

test("an unconfigured grant file keeps the admission grant", () => {
  assert.equal(readRenewedRunGrant(undefined, companyId, runId), null);
  assert.equal(readRenewedRunGrant("  ", companyId, runId), null);
});

test("the newest renewed grant replaces the previous one atomically", async () => {
  const path = join(grantDirectory(), `${runId}.json`);
  await writeRunGrantFile(path, { company_id: companyId, run_id: runId, payload: "p1", signature: "s1" });
  await writeRunGrantFile(path, { company_id: companyId, run_id: runId, payload: "p2", signature: "s2" });
  assert.deepEqual(readRenewedRunGrant(path, companyId, runId), { payload: "p2", signature: "s2" });
  assert.deepEqual(readdirSync(join(path, "..")), [`${runId}.json`], "no temporary file is left behind");
});

test("a grant file for another run or company refuses", async () => {
  const path = join(grantDirectory(), `${runId}.json`);
  await writeRunGrantFile(path, { company_id: companyId, run_id: runId, payload: "p", signature: "s" });
  assert.throws(() => readRenewedRunGrant(path, companyId, "1f3a8891-841e-4e54-b60e-6d815e02bce4"), /does not match/);
  assert.throws(() => readRenewedRunGrant(path, "7fb1006c-049f-4e9a-aa8e-dd9d2f2f071f", runId), /does not match/);
});

test("a shared, symlinked or relative grant file refuses", async () => {
  const path = join(grantDirectory(), `${runId}.json`);
  await writeRunGrantFile(path, { company_id: companyId, run_id: runId, payload: "p", signature: "s" });
  chmodSync(path, 0o644);
  assert.throws(() => readRenewedRunGrant(path, companyId, runId), /private regular file/);
  chmodSync(path, 0o600);
  const link = `${path}.link`;
  symlinkSync(path, link);
  assert.throws(() => readRenewedRunGrant(link, companyId, runId), /private regular file/);
  assert.throws(() => readRenewedRunGrant("grants/run.json", companyId, runId), /absolute/);
});

test("a malformed grant file refuses instead of falling back", () => {
  const directory = mkdtempSync(join(tmpdir(), "run-grant-file-"));
  const path = join(directory, "grant.json");
  writeFileSync(path, "{not json", { mode: 0o600 });
  assert.throws(() => readRenewedRunGrant(path, companyId, runId), /not valid JSON/);
});

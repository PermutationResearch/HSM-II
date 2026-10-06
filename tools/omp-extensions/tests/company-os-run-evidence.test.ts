import { describe, expect, test } from "bun:test";
import { chmodSync, mkdtempSync, symlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { renewedRunGrant } from "../extensions/company-os-run-evidence";

const companyId = "083b7e62-ff0b-47aa-9c89-bf9e09ffd883";
const runId = "e32d7547-027f-47a4-8560-e3c6c3eb2615";

function grantFile(body: Record<string, unknown>, mode = 0o600): string {
  const path = join(mkdtempSync(join(tmpdir(), "run-evidence-grant.")), "grant.json");
  writeFileSync(path, JSON.stringify(body), { mode });
  chmodSync(path, mode);
  return path;
}

const renewed = {
  schema: "hsm.company_os.run_grant_file.v1",
  company_id: companyId,
  run_id: runId,
  payload: "renewed-payload",
  signature: "renewed-signature",
};

describe("renewed run grant for OMP evidence", () => {
  test("no configured file keeps the admission grant", () => {
    expect(renewedRunGrant(undefined, companyId, runId)).toBeNull();
  });

  test("a private file for this run supplies the renewed grant", () => {
    expect(renewedRunGrant(grantFile(renewed), companyId, runId)).toEqual({
      payload: "renewed-payload",
      signature: "renewed-signature",
    });
  });

  test("a file for another run refuses", () => {
    const path = grantFile({ ...renewed, run_id: "1f3a8891-841e-4e54-b60e-6d815e02bce4" });
    expect(() => renewedRunGrant(path, companyId, runId)).toThrow(/does not match/);
  });

  test("a shared or symlinked file refuses", () => {
    expect(() => renewedRunGrant(grantFile(renewed, 0o644), companyId, runId)).toThrow(/private regular file/);
    const path = grantFile(renewed);
    symlinkSync(path, `${path}.link`);
    expect(() => renewedRunGrant(`${path}.link`, companyId, runId)).toThrow(/private regular file/);
  });
});

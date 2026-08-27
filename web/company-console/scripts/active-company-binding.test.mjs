import assert from "node:assert/strict";
import { chmodSync, mkdtempSync, readFileSync, statSync, symlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import {
  clearActiveCompanySelection,
  persistActiveCompanyBinding,
  readActiveCompanyId,
  readStoredCompanyBinding,
} from "../app/lib/active-company-binding.ts";

const COMPANY_A = "11111111-1111-4111-8111-111111111111";
const COMPANY_B = "22222222-2222-4222-8222-222222222222";

test("verified company bindings are private, tenant-indexed, and selected without exposing credentials", async () => {
  const authHome = mkdtempSync(join(tmpdir(), "company-os-active-binding-"));
  chmodSync(authHome, 0o700);
  const env = { HSM_COMPANY_OS_AUTH_HOME: authHome };

  await persistActiveCompanyBinding({ companyId: COMPANY_A, principalToken: "principal-a" }, env);
  await persistActiveCompanyBinding({ companyId: COMPANY_B, principalToken: "principal-b" }, env);

  assert.equal(await readActiveCompanyId(env), COMPANY_B);
  assert.deepEqual(await readStoredCompanyBinding(COMPANY_A, env), {
    companyId: COMPANY_A,
    principalToken: "principal-a",
  });
  assert.deepEqual(await readStoredCompanyBinding(COMPANY_B, env), {
    companyId: COMPANY_B,
    principalToken: "principal-b",
  });

  const activePath = join(authHome, "company-os-active-company.env");
  const tenantPath = join(authHome, "company-os-tenants", `${COMPANY_B}.env`);
  assert.equal(statSync(activePath).mode & 0o777, 0o600);
  assert.equal(statSync(tenantPath).mode & 0o777, 0o600);
  assert.doesNotMatch(readFileSync(activePath, "utf8"), /principal-b/);

  await clearActiveCompanySelection(COMPANY_A, env);
  assert.equal(await readActiveCompanyId(env), COMPANY_B, "a stale browser session cannot clear another tenant selection");
  await clearActiveCompanySelection(COMPANY_B, env);
  assert.equal(await readActiveCompanyId(env), null);
});

test("unsafe tenant credential paths fail closed", async () => {
  const authHome = mkdtempSync(join(tmpdir(), "company-os-active-binding-unsafe-"));
  chmodSync(authHome, 0o700);
  const tenants = join(authHome, "company-os-tenants");
  const target = join(authHome, "target.env");
  await persistActiveCompanyBinding({ companyId: COMPANY_A, principalToken: "principal-a" }, {
    HSM_COMPANY_OS_AUTH_HOME: authHome,
  });
  const tenantPath = join(tenants, `${COMPANY_A}.env`);
  const original = readFileSync(tenantPath, "utf8");
  await import("node:fs/promises").then(({ rename, writeFile }) =>
    rename(tenantPath, target).then(() => writeFile(target, original, { mode: 0o600 })),
  );
  symlinkSync(target, tenantPath);

  await assert.rejects(
    readStoredCompanyBinding(COMPANY_A, { HSM_COMPANY_OS_AUTH_HOME: authHome }),
    /non-symlink/,
  );
});

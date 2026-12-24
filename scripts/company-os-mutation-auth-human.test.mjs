import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import {
  assertGateRejects,
  checkSharedCopyIsClean,
  runInventory,
  withFixture,
} from "./lib/company-os-mutation-auth-fixture.mjs";

test("nested navigator admission still requires the actual scoped lock and revalidation", () => {
  withFixture(({ fixture, patch }) => {
    const restore = patch("src/company_os/company_navigator/lifecycle.rs", (source) =>
      source.replace(
        "crate::company_os::http_api::lock_mutation_authority_tx(tx, company_id, scope)",
        "removed_authority_lock(tx, company_id, scope)",
      ),
    );
    assertGateRejects(fixture, "admit_tx_with_scope");
    restore();
    patch("src/company_os/company_navigator/lifecycle.rs", (source) =>
      source.replace(
        "crate::company_os::http_api::revalidate_mutation_admission_tx(",
        "removed_principal_revalidation(",
      ),
    );
    assertGateRejects(fixture, "admit_tx_with_scope");
  });
});

test("surface pool admission loses its proof when principal revalidation is removed", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/surfaces.rs", (source) =>
      source.replace(
        "super::http_api::revalidate_mutation_admission_tx(&mut tx, headers, admission, SCOPE)",
        "removed_principal_revalidation(&mut tx, headers, admission, SCOPE)",
      ),
    );
    assertGateRejects(fixture, "admitted_tx");
  });
});

test("workflow frame scope wrapper cannot hide removal of its canonical lock", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/workflow_frames.rs", (source) =>
      source.replace(
        "super::http_api::lock_mutation_authority_tx(&mut tx, company_id, scope)",
        "removed_authority_lock(&mut tx, company_id, scope)",
      ),
    );
    assertGateRejects(fixture, "begin_write_with_scope");
  });
});

test("protected human authority preserves the existing public inventory boundary", () => {
  const result = runInventory();
  assert.equal(result.status, 0, result.stderr || result.stdout);
  assert.equal(JSON.parse(result.stdout).summary.classification_errors, 0);
});

for (const [name, before, after] of [
  [
    "token lock",
    "FOR SHARE OF token,membership,identity,device_authorization,device",
    "FOR SHARE OF membership,identity,device_authorization,device",
  ],
  [
    "membership lock",
    "FOR SHARE OF token,membership,identity,device_authorization,device",
    "FOR SHARE OF token,identity,device_authorization,device",
  ],
  [
    "identity lock",
    "FOR SHARE OF token,membership,identity,device_authorization,device",
    "FOR SHARE OF token,membership,device_authorization,device",
  ],
  [
    "authorization lock",
    "FOR SHARE OF token,membership,identity,device_authorization,device",
    "FOR SHARE OF token,membership,identity,device",
  ],
  [
    "device lock",
    "FOR SHARE OF token,membership,identity,device_authorization,device",
    "FOR SHARE OF token,membership,identity,device_authorization",
  ],
  [
    "role projection",
    "SELECT membership.id, identity.id, membership.role",
    "SELECT membership.id, identity.id, 'owner'::text",
  ],
  ["device liveness", "AND device.status='active'", "AND true"],
  [
    "tenant assertion",
    "PERFORM public.company_authority_assert_tenant(p_company_id);",
    "PERFORM 1;",
  ],
  ["actor binding", "AND token.principal=p_actor", "AND true"],
  [
    "authorization version",
    "AND token.authorization_version=membership.authorization_version",
    "AND true",
  ],
  ["explicit revocation", "AND token.revoked_at IS NULL", ""],
  [
    "expiry mode",
    "NOT p_require_unexpired_token OR token.expires_at IS NULL OR token.expires_at>clock_timestamp()",
    "TRUE",
  ],
  [
    "definer boundary",
    "LANGUAGE plpgsql VOLATILE SECURITY DEFINER",
    "LANGUAGE plpgsql VOLATILE SECURITY INVOKER",
  ],
  [
    "safe search path",
    "SET search_path = pg_catalog, public",
    "SET search_path = public, attacker",
  ],
  [
    "PUBLIC revoke",
    "REVOKE ALL ON FUNCTION public.company_human_decider_authority_lock(UUID,UUID,TEXT,BOOLEAN) FROM PUBLIC;",
    "",
  ],
  ["runtime EXECUTE", "TO hsm_company_runtime;", "TO hsm_company_readonly;"],
]) {
  test(`protected human authority cannot lose its ${name}`, () => {
    withFixture(({ fixture, patch }) => {
      patch("migrations/20261013020300__human_decider_authority_lock.sql", (source) =>
        source.replace(before, after),
      );
      assertGateRejects(fixture, "human-membership-approval");
    });
  });
}

test("protected human authority rejects a later PUBLIC execution grant", () => {
  withFixture(({ fixture }) => {
    writeFileSync(
      join(fixture, "migrations/99999999999999__public_human_authority.sql"),
      "GRANT EXECUTE ON FUNCTION public.company_human_decider_authority_lock(UUID,UUID,TEXT,BOOLEAN) TO PUBLIC;\n",
    );
    assertGateRejects(fixture, "human-membership-approval");
  });
});

test("protected human authority cannot discard the caller expiry argument", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/tool_call_approvals/authority.rs", (source) =>
      source.replace(".bind(require_unexpired_token)", ".bind(false)"),
    );
    assertGateRejects(fixture, "human-membership-approval");
  });
});

test("protected standing authority must preserve its expiry policy and human-owner role filter", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/tool_call_approvals/authority.rs", (source) =>
      source.replace(
        "human_decider_authority_tx(tx, company_id, actor, governance, false)",
        "human_decider_authority_tx(tx, company_id, actor, governance, true)",
      ),
    );
    assertGateRejects(fixture, "human-membership-approval");
  });
});

test("world grant child routes require their parent helper to revalidate live human authority", () => {
  withFixture(({ fixture, patch }) => {
    const restore = patch("src/company_os/world_http.rs", (source) =>
      source.replace("async fn human_decision_tx", "async fn removed_human_decision_tx"),
    );
    assertGateRejects(fixture, "human_decision_tx");
    restore();
    patch("src/company_os/world_http.rs", (source) =>
      source.replace("super::agent_oversight::role_is_owner_or_admin(&authority.role)", "true"),
    );
    assertGateRejects(fixture, "role_is_owner_or_admin");
  });
});

checkSharedCopyIsClean();

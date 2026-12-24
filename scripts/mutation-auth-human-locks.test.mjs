import assert from "node:assert/strict";
import test from "node:test";
import {
  assertGateRejects,
  checkSharedCopyIsClean,
  withFixture,
} from "./lib/mutation-auth-fixture.mjs";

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

checkSharedCopyIsClean();

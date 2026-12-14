import test from "node:test";
import { withFixture, assertGateRejects } from "./fixture.mjs";

for (const [name, before, after] of [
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

import test from "node:test";
import { withFixture, assertGateRejects } from "./fixture.mjs";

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

import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import {
  assertGateRejects,
  checkSharedCopyIsClean,
  withFixture,
} from "./lib/mutation-auth-fixture.mjs";

test("generic protected helper proof follows the newest SQL definition", () => {
  withFixture(({ fixture, patch }) => {
    const path = "migrations/20260806170000__claim_principal_lock_definer.sql";
    const original = readFileSync(join(fixture, path), "utf8");
    const start = original.indexOf(
      "CREATE OR REPLACE FUNCTION public.company_principal_agent_lock",
    );
    const end = original.indexOf("$$;", original.indexOf("AS $$", start)) + 3;
    const replacement = original.slice(start, end).replace("FOR SHARE OF token, agent", "");
    writeFileSync(
      join(fixture, "migrations/99999999999999__weakened_principal_lock.sql"),
      replacement,
    );
    assertGateRejects(fixture, "company_principal_agent_lock");
  });
});

test("application authority cannot borrow an unrelated method named invoke", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/extension_transport.rs", (source) =>
      source.replace(
        "match host\n        .invoke(payload, &extension_id, &extension_version)",
        "match unrelated_host\n        .invoke(payload, &extension_id, &extension_version)",
      ),
    );
    assertGateRejects(fixture, "/extensions/applications");
  });
});

test("outside-agent human consent must retain expiring human authority", () => {
  withFixture(({ fixture, patch }) => {
    patch("migrations/20261013020000__outside_agent_consent.sql", (source) =>
      source.replace("AND t.expires_at>clock_timestamp()", ""),
    );
    assertGateRejects(fixture, "company_outside_agent_human_authority");
  });
});

test("protected human authority cannot acquire runtime ownership", () => {
  withFixture(({ fixture }) => {
    writeFileSync(
      join(fixture, "migrations/99999999999999__runtime_human_authority_owner.sql"),
      "ALTER FUNCTION public.company_human_decider_authority_lock(UUID,UUID,TEXT,BOOLEAN) OWNER TO hsm_company_runtime;\n",
    );
    assertGateRejects(fixture, "human-membership-approval");
  });
});

test("protected human authority proof follows its newest SQL body", () => {
  withFixture(({ fixture }) => {
    const source = readFileSync(
      join(fixture, "migrations/20261013020300__human_decider_authority_lock.sql"),
      "utf8",
    );
    writeFileSync(
      join(fixture, "migrations/99999999999999__weakened_human_authority.sql"),
      source
        .replace("CREATE FUNCTION", "CREATE OR REPLACE FUNCTION")
        .replace(
          "FOR SHARE OF token,membership,identity,device_authorization,device",
          "FOR SHARE OF token",
        ),
    );
    assertGateRejects(fixture, "human-membership-approval");
  });
});

test("protected human authority cannot borrow a comment-only active approval helper", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/http_ops.rs", (source) => {
      const start = source.indexOf("pub(crate) async fn require_human_approval_principal_tx(");
      const end = source.indexOf("fn mutation_path_is_membership_self_service(", start);
      const changed = source
        .slice(start, end)
        .replace(
          "super::tool_call_approvals::active_human_decider_authority_tx(",
          "unverified_human_authority_tx(",
        )
        .replace(
          "    Ok((actor, governance))",
          "    // active_human_decider_authority_tx(\n    Ok((actor, governance))",
        );
      return source.slice(0, start) + changed + source.slice(end);
    });
    assertGateRejects(fixture, "human-membership-approval");
  });
});

test("protected standing authority cannot borrow a comment-only owner filter", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/tool_call_approvals/authority.rs", (source) =>
      source.replace(
        "super::super::agent_oversight::role_is_owner_or_admin(&authority.role)",
        "true /* role_is_owner_or_admin(&authority.role) */",
      ),
    );
    assertGateRejects(fixture, "human-membership-approval");
  });
});

test("protected human authority cannot hide runtime ownership behind a quoted role", () => {
  withFixture(({ fixture }) => {
    writeFileSync(
      join(fixture, "migrations/99999999999999__quoted_runtime_human_owner.sql"),
      'ALTER FUNCTION public.company_human_decider_authority_lock(UUID,UUID,TEXT,BOOLEAN) OWNER TO "hsm_company_runtime";\n',
    );
    assertGateRejects(fixture, "human-membership-approval");
  });
});

checkSharedCopyIsClean();

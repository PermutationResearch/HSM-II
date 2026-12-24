import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import {
  assertGateRejects,
  checkSharedCopyIsClean,
  runInventory,
  withFixture,
} from "./lib/company-os-mutation-auth-fixture.mjs";

for (const [routine, migration] of [
  ["company_human_cli_session_issue", "migrations/20261002010000__cli_refresh_token_purpose.sql"],
  ["company_human_agent_app_session_issue", "migrations/20261007150000__agent_app_sessions.sql"],
]) {
  test(`gate rejects ${routine} when its SQL issuer loses authority locks`, () => {
    withFixture(({ fixture, patch }) => {
      patch(migration, (source) => {
        const start = source.indexOf(`CREATE OR REPLACE FUNCTION public.${routine}(`);
        assert.ok(start >= 0);
        return (
          source.slice(0, start) +
          source.slice(start).replace("FOR UPDATE OF device_auth, membership;", ";")
        );
      });
      assertGateRejects(fixture, `specialized issuer lacks live locked human authority`);
    });
  });
  test(`gate rejects ${routine} when its SQL issuer stops checking live membership`, () => {
    withFixture(({ fixture, patch }) => {
      patch(migration, (source) => {
        const start = source.indexOf(`CREATE OR REPLACE FUNCTION public.${routine}(`);
        assert.ok(start >= 0);
        return (
          source.slice(0, start) +
          source
            .slice(start)
            .replace("membership.status='active' AND membership.role IN ('owner','admin')", "TRUE")
        );
      });
      assertGateRejects(fixture, `specialized issuer lacks live locked human authority`);
    });
  });
}

test("outbox enrollment cannot trust an executor bound to another company", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/bead_outbox.rs", (source) =>
      source.replace("== Some(company_id)", "== Some(Uuid::nil())"),
    );
    assertGateRejects(fixture, "specialized outbox issuer lacks verified enrollment authority");
  });
});

test("outbox worker refresh cannot rotate credentials without authority locks", () => {
  withFixture(({ fixture, patch }) => {
    patch("migrations/20261007140000__beads_outbox_worker_enrollment.sql", (source) =>
      source.replace("FOR UPDATE OF token, agent;", ";"),
    );
    assertGateRejects(fixture, "specialized outbox issuer lacks verified enrollment authority");
  });
});

test("human write authority cannot delegate to the standing-grant expiry policy", () => {
  withFixture(({ fixture }) => {
    const baseline = JSON.parse(runInventory(fixture).stdout).classification_errors;
    const authorityError = (error) =>
      /human-membership-approval|live, share-locked human membership/.test(error);
    assert.ok(
      !baseline.some(authorityError),
      "live human authority must be proven before the mutation",
    );
    const path = join(fixture, "src/company_os/tool_call_approvals/authority.rs");
    const original = readFileSync(path, "utf8");
    const weakened = original.replace(
      "human_decider_authority_tx(tx, company_id, actor, governance, true).await",
      "human_decider_authority_tx(tx, company_id, actor, governance, false).await",
    );
    assert.notEqual(weakened, original, "expiry-policy mutation must apply");
    writeFileSync(path, weakened);
    const result = runInventory(fixture);
    assert.equal(result.status, 1, "inventory must reject the expired-token write policy");
    const errors = JSON.parse(result.stdout).classification_errors;
    assert.ok(errors.some(authorityError), "the human write authority proof must reject false");
    assert.deepEqual(
      errors.filter((error) => !authorityError(error) && baseline.includes(error)),
      baseline,
    );
    writeFileSync(path, original);
    assert.deepEqual(
      JSON.parse(runInventory(fixture).stdout).classification_errors,
      baseline,
      "restoring the true wrapper must restore the exact baseline",
    );
  });
});

test("world repair publication refuses a missing transaction-owned executor authentication", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/world_repairs/gates.rs", (source) =>
      source.replaceAll(
        "bead_outbox::authenticate_executor_tx(&mut tx, c, &h).await?",
        "unreviewed_executor(&mut tx, c, &h).await?",
      ),
    );
    assertGateRejects(fixture, "world repair executor transaction authority is not proven");
  });
});

test("world repair bypass refuses a widened runtime path predicate", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/http_ops/world_repair_admission.rs", (source) =>
      source.replace("_ => false,", "_ => true,"),
    );
    assertGateRejects(fixture, "reviewed exact UUID/path predicate");
  });
});

test("desktop exchange evidence cannot survive removal of its transaction-owned device authentication", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/human_access/desktop_agent.rs", (source) =>
      source.replace(
        "verify_device_request_tx(tx, headers,",
        "unreviewed_device_auth(tx, headers,",
      ),
    );
    assertGateRejects(fixture, "verify_device_request_tx(");
  });
});

test("a lock call preserved only in a comment cannot authorize the agent lifecycle family", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/agents.rs", (source) =>
      source.replace(
        "    super::http_api::lock_mutation_authority_tx(\n",
        "    // super::http_api::lock_mutation_authority_tx(tx, company_id, SCOPE_POLICY);\n    removed_authority_lock(\n",
      ),
    );
    assertGateRejects(fixture, "does not take the canonical authority lock");
  });
});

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

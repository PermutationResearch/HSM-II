import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import {
  assertGateRejects,
  checkSharedCopyIsClean,
  runInventory,
  withFixture,
} from "./lib/mutation-auth-fixture.mjs";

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

checkSharedCopyIsClean();

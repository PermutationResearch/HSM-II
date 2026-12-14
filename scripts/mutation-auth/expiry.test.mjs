import test from "node:test";
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { withFixture, assertGateRejects } from "./fixture.mjs";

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

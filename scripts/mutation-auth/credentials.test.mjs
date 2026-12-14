import test from "node:test";
import { withFixture, assertGateRejects } from "./fixture.mjs";

test("outside-agent routes cannot borrow an unrelated same-named handler", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/outside_agents.rs", (source) =>
      source.replace("post(clients::register)", "post(unregistered::register)"),
    );
    assertGateRejects(fixture, "/outside-agents/clients");
  });
});

test("outside-agent special authority fails when its reachable bridge verifier is removed", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/outside_agents.rs", (source) =>
      source.replace(
        "verify_principal_token_read_only_tx(tx, company, token)",
        "unverified_bridge_principal(tx, company, token)",
      ),
    );
    assertGateRejects(fixture, "authenticate");
  });
});

test("outside-agent human consent cannot lose its protected authority row lock", () => {
  withFixture(({ fixture, patch }) => {
    patch("migrations/20261013020000__outside_agent_consent.sql", (source) =>
      source.replace("FOR SHARE OF m,h,a,d", ""),
    );
    assertGateRejects(fixture, "company_outside_agent_human_authority");
  });
});

test("outside-agent grant liveness cannot discard the sealed human authority epoch", () => {
  withFixture(({ fixture, patch }) => {
    patch("migrations/20261013020000__outside_agent_consent.sql", (source) =>
      source.replace("AND he.epoch=g.human_identity_epoch", ""),
    );
    assertGateRejects(fixture, "company_outside_agent_grant_is_live");
  });
});

for (const [name, before, after, diagnostic] of [
  [
    "PKCE",
    "URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())) == challenge",
    "true",
    "verify_pkce",
  ],
  ["action mode allowlist", 'mode == "manage_chats"', "true", "tool_allowed"],
]) {
  test(`outside-agent code exchange must retain ${name}`, () => {
    withFixture(({ fixture, patch }) => {
      patch("src/company_os/outside_agents/credentials.rs", (source) =>
        source.replace(before, after),
      );
      assertGateRejects(fixture, diagnostic);
    });
  });
}

test("CLI grant proof uses the newest SQL issuer definition rather than historical lock text", () => {
  withFixture(({ fixture, patch }) => {
    // The older issuer remains in the migration history. It must not lend its
    // lock to a weaker replacement that the runtime actually installs last.
    patch("migrations/20261002010000__cli_refresh_token_purpose.sql", (source) =>
      source.replace("FOR UPDATE OF device_auth, membership;", ";"),
    );
    assertGateRejects(fixture, "company_human_cli_session_issue");
  });
});

test("MCP credential issuance cannot lose its active session lock", () => {
  withFixture(({ fixture, patch }) => {
    patch(
      "src/company_os/cli_auth.rs",
      (source) =>
        source.slice(0, source.indexOf("async fn issue_mcp_credential(")) +
        source
          .slice(source.indexOf("async fn issue_mcp_credential("))
          .replace(
            "lock_cli_session_tx(&mut tx, body.company_id, agent_id).await?;",
            "unlocked_cli_session(&mut tx, body.company_id, agent_id).await?;",
          ),
    );
    assertGateRejects(fixture, "/cli-auth/mcp-credential");
  });
});

test("MCP credential issuance cannot lose its latest actor hash binding", () => {
  withFixture(({ fixture, patch }) => {
    patch(
      "migrations/20261007150000__agent_app_sessions.sql",
      (source) =>
        source.slice(
          0,
          source.indexOf("CREATE OR REPLACE FUNCTION public.company_cli_bind_refresh_actor("),
        ) +
        source
          .slice(
            source.indexOf("CREATE OR REPLACE FUNCTION public.company_cli_bind_refresh_actor("),
          )
          .replace(
            "(token.principal_kind = 'company_agent' AND agent.name = p_actor)",
            "(token.principal_kind = 'company_agent')",
          ),
    );
    assertGateRejects(fixture, "company_cli_bind_refresh_actor");
  });
});

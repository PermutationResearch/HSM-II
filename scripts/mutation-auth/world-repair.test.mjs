import test from "node:test";
import assert from "node:assert/strict";
import { cpSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { runInventory, withFixture, assertGateRejects, root, FIXTURE_PATHS } from "./fixture.mjs";

test("human write authority cannot delegate to the standing-grant expiry policy", () => {
  const fixture = mkdtempSync(join(tmpdir(), "hsm-human-authority-gate-"));
  try {
    for (const path of FIXTURE_PATHS) {
      const target = join(fixture, path);
      mkdirSync(dirname(target), { recursive: true });
      cpSync(join(root, path), target, { recursive: true });
    }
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
  } finally {
    rmSync(fixture, { recursive: true, force: true });
  }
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

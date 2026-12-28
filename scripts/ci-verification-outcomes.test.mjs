import test from "node:test";
import assert from "node:assert/strict";
import { realpathSync } from "node:fs";
import { join } from "node:path";
import { execFileSync } from "node:child_process";
import { company, ledger, seed, settlement } from "./ci-verification-postgres.mjs";
test("outcomes separate execution, settlement and evidence across tenants", (t) => {
  const { env, sql } = ledger(t);
  const data = realpathSync(sql("SHOW data_directory").trim());
  assert.equal(data, realpathSync(join(env.PGHOST, "data")));
  if (process.platform === "linux" && process.env.RUNNER_ENVIRONMENT === "github-hosted")
    assert.match(data, /^\/dev\/shm\/hsm-feedback-[^/]+\/data$/);
  seed(sql);
  seed(sql, company.slice(0, -1) + "2");
  const read = () =>
    JSON.parse(
      execFileSync(process.execPath, ["scripts/ci-verification-outcomes.mjs", company], {
        env,
        encoding: "utf8",
      }),
    );
  const open = read();
  assert.equal(open.length, 1);
  assert.equal(open[0].settlement, null);
  sql(settlement);
  const [settled] = read();
  assert.equal(settled.settlement, "committed");
  assert.equal(settled.feedback, "overdue");
  sql(`INSERT INTO company_decision_episode_events(company_id,episode_id,sequence,event_kind,event_document,previous_event_hash,event_hash)
 VALUES ('${company}','${company}',2,'outcome_observed','{"kind":"outcome_observed","body":{"status":"mature","measures":[{"metric":"reopens","value":{"state":"known","canonical_value":"1","unit":"count","provenance":"observed"}}]}}','sha256:'||repeat('b',64),'sha256:'||repeat('c',64));`);
  const [observed] = read();
  assert.equal(observed.feedback, "measured");
  assert.equal(observed.episode_measures[0].value.canonical_value, "1");
  assert.equal(observed.execution_binding_id, company);
  assert.equal(observed.observation_hash, "sha256:" + "c".repeat(64));
});

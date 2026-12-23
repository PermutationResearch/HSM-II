import test from "node:test";
import assert from "node:assert/strict";
import { company, ledger, seed, settlement } from "./ci-verification-postgres.mjs";
import { assess, replay } from "./ci-repair-learning.mjs";

const key = "full / node:scripts | Enforce total running budget";
const history = ["failure", "success", "failure"].map((result, index) => ({
  outcomes: { [key]: result },
  sha: String(index + 1).repeat(40),
  run: index + 1,
  attempt: 1,
}));
const change = {
  before: history[0].sha,
  after: history[1].sha,
  author: "Owner",
  head: "a".repeat(40),
  files: ["scripts/ci-budget.mjs"],
  pr: 1,
};

test("exhaustive approval matrix: only independent, current, unopposed human review permits replay", () => {
  const flags = [false, true];
  let count = 0;
  for (const independent of flags)
    for (const current of flags)
      for (const trusted of flags)
        for (const human of flags)
          for (const opposed of flags)
            for (const dismissed of flags) {
              const review = {
                user: { type: human ? "User" : "Bot", login: independent ? "Reviewer" : "owner" },
                state: "APPROVED",
                author_association: trusted ? "MEMBER" : "NONE",
                commit_id: current ? change.head : "b".repeat(40),
              };
              const reviews = [review];
              if (opposed)
                reviews.push({
                  ...review,
                  user: { type: "User", login: "third" },
                  author_association: "OWNER",
                  state: "CHANGES_REQUESTED",
                });
              if (dismissed)
                reviews.push({
                  ...review,
                  user: { ...review.user, login: review.user.login.toUpperCase() },
                  state: "DISMISSED",
                });
              const [lesson] = assess(history, [{ ...change, reviews }]);
              const authorized =
                independent && current && trusted && human && !opposed && !dismissed;
              assert.equal(lesson.action === "replay", authorized, JSON.stringify(reviews));
              if (authorized) {
                for (const invalid of [
                  { retired: true },
                  { confidence: 0 },
                  { recurrences: 2 },
                  { dependencies: ["scripts/ci-prepare-suite.mjs"] },
                ])
                  assert.throws(
                    () => replay(".", history[2].sha, { ...lesson, ...invalid }),
                    /authorization/,
                  );
              }
              count++;
            }
  assert.equal(count, 64);
});

test("Postgres refuses invented disposition, ledger edits and cross-company reads", (t) => {
  const { sql } = ledger(t);
  seed(sql);
  const other = company.slice(0, -1) + "2";
  seed(sql, other);
  assert.throws(
    () => sql(settlement.replace("'committed'", "'failed'")),
    /does not match canonical/,
  );
  sql(settlement);
  assert.throws(() => sql("DELETE FROM company_decision_settlement_bindings"), /append-only/);
  sql(
    "CREATE ROLE observer; GRANT SELECT ON company_decision_execution_bindings,company_decision_settlement_bindings TO observer;",
  );
  for (const tenant of [company, other]) {
    const visible =
      sql(`BEGIN; SET LOCAL ROLE observer; SET LOCAL app.current_company_id='${tenant}';
 SELECT company_id FROM company_decision_execution_bindings;
 SELECT count(*) FROM company_decision_settlement_bindings;ROLLBACK;`);
    assert.equal(visible.trim(), tenant + "\n" + (tenant === company ? "1" : "0"));
  }
});

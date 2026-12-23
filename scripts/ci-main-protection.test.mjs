import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { execFileSync } from "node:child_process";

test("only main requires the proven unconditional Actions checks", () => {
  const policy = JSON.parse(
    readFileSync(new URL("../config/ci-main-ruleset.json", import.meta.url), "utf8"),
  );
  assert.equal(policy.target, "branch");
  assert.equal(policy.enforcement, "active");
  assert.deepEqual(policy.conditions, { ref_name: { include: ["refs/heads/main"], exclude: [] } });
  assert.deepEqual(policy.bypass_actors, []);
  assert.equal(policy.rules.length, 1);
  assert.equal(policy.rules[0].type, "required_status_checks");
  const checks = policy.rules[0].parameters.required_status_checks;
  const workflows = {
    "full-suite": ["inventory"],
    "ci-cognitive-infra": ["clippy", "minimal-native-agent"],
  };
  assert.deepEqual(
    checks,
    Object.values(workflows)
      .flat()
      .map((context) => ({ context, integration_id: 15368 })),
  );
  for (const [file, contexts] of Object.entries(workflows)) {
    const input = readFileSync(new URL("../.github/workflows/" + file + ".yml", import.meta.url));
    const { on, jobs } = JSON.parse(
      execFileSync(
        "bun",
        [
          "-e",
          'console.log(JSON.stringify(Bun.YAML.parse(require("node:fs").readFileSync(0,"utf8"))))',
        ],
        { input },
      ),
    );
    for (const event of ["pull_request", "merge_group"]) {
      assert.equal(on[event], null, file + " must run on all " + event + " events");
    }
    for (const context of contexts) {
      const job = jobs[context];
      assert.equal(job.name ?? context, context);
      for (const field of ["if", "needs", "strategy", "continue-on-error"])
        assert.equal(job[field], undefined, context + " " + field);
      assert.ok(job.steps.some((step) => step.run && !step.if && !step["continue-on-error"]));
    }
  }
});

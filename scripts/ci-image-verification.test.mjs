import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { verifyPromotion } from "./ci-image-verification.mjs";

const sha = "a".repeat(40);
const jobs = {
  "company-os.yml": [
    "static-contracts",
    "rust-compile-and-routes",
    "console-tests",
    "postgres-sacred-loops",
    "docker-image",
  ],
  "full-suite.yml": ["Full suite gate"],
  "ci-cognitive-infra.yml": [
    "clippy",
    "minimal-native-agent",
    "Offline correctness",
    "Live provider evaluations",
    "Cognitive runtime gate",
  ],
};
function check(change = () => {}) {
  const seen = [];
  return verifyPromotion(
    async (path) => {
      if (path === "commits/main") return { sha };
      const docs = Object.entries(jobs);
      const ix = docs.findIndex(([file]) =>
        path.startsWith("actions/workflows/" + file + "/runs?"),
      );
      if (ix >= 0) {
        const file = docs[ix][0];
        const run = {
          id: ix + 1,
          run_attempt: 2,
          event: "push",
          head_branch: "main",
          head_sha: sha,
          head_repository: { id: 42 },
          path: ".github/workflows/" + file,
          status: "completed",
          conclusion: "success",
        };
        const page = { total_count: 1, workflow_runs: [run] };
        change({ file, run, page });
        return page;
      }
      const [, id] = path.match(/^actions\/runs\/(\d+)\/attempts\/2\/jobs\?per_page=100$/);
      const [file, names] = docs[id - 1];
      seen.push(file);
      const page = {
        total_count: names.length,
        jobs: names.map((name) => ({
          name,
          head_sha: sha,
          status: "completed",
          conclusion: "success",
        })),
      };
      change({ file, page });
      return page;
    },
    { sha, repoId: 42, ref: "refs/heads/main" },
  ).then(() => seen.sort());
}

test("promotion verifies all workflows and jobs at the successful attempt", async () => {
  assert.deepEqual(await check(), Object.keys(jobs).sort());
});
test("wrong source, incomplete runs and failed or skipped product checks block promotion", async () => {
  for (const patch of [
    { head_sha: "b".repeat(40) },
    { event: "pull_request" },
    { head_branch: "other" },
    { head_repository: { id: 43 } },
    { path: "other" },
    { status: "in_progress" },
    { conclusion: "failure" },
  ])
    await assert.rejects(
      check(({ run }) => {
        if (run) Object.assign(run, patch);
      }),
    );
  for (const [file, names] of Object.entries(jobs))
    for (const name of names)
      for (const conclusion of ["skipped", "failure", "cancelled", null])
        await assert.rejects(
          check((x) => {
            if (x.file === file && !x.run)
              x.page.jobs.find((job) => job.name === name).conclusion = conclusion;
          }),
        );
  await assert.rejects(
    check(({ page }) => {
      page.total_count++;
    }),
  );
  await assert.rejects(
    check(({ page }) => {
      if (page.jobs) page.jobs = [];
    }),
  );
});
test("manifest requires verification before credentials or tag creation", () => {
  const input = readFileSync(new URL("../.github/workflows/company-os-image.yml", import.meta.url));
  const { jobs } = JSON.parse(
    execFileSync(
      "bun",
      [
        "-e",
        'console.log(JSON.stringify(Bun.YAML.parse(require("node:fs").readFileSync(0,"utf8"))))',
      ],
      { input },
    ),
  );
  assert.deepEqual(jobs.manifest.needs, ["build", "verification"]);
  assert.equal(jobs.manifest.if, undefined);
  assert.deepEqual(jobs.verification.permissions, { actions: "read", contents: "read" });
  assert.ok(
    jobs.verification.steps.some(
      (step) =>
        step.run === "node scripts/ci-image-verification.mjs" &&
        !step.if &&
        !step["continue-on-error"],
    ),
  );
});

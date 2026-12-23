import { pathToFileURL } from "node:url";
import { setTimeout as delay } from "node:timers/promises";

const required = {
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
class Pending extends Error {}

export async function verifyPromotion(read, { sha, repoId, ref }) {
  if (!/^[a-f0-9]{40}$/.test(sha) || !Number.isSafeInteger(repoId) || repoId <= 0)
    throw new Error("Missing source identity");
  if (ref !== "refs/heads/main" && !ref?.startsWith("refs/tags/v"))
    throw new Error("Unsupported release ref");
  const pending = [];
  for (const [file, names] of Object.entries(required)) {
    const page = await read(
      `actions/workflows/${file}/runs?event=push&branch=main&head_sha=${sha}&per_page=2`,
    );
    const [run] = page.workflow_runs;
    if (
      page.total_count !== 1 ||
      page.workflow_runs.length !== 1 ||
      run.event !== "push" ||
      run.head_branch !== "main" ||
      run.head_sha !== sha ||
      run.path !== ".github/workflows/" + file ||
      run.head_repository?.id !== repoId ||
      !Number.isSafeInteger(run.id) ||
      !Number.isSafeInteger(run.run_attempt)
    )
      throw new Error(file + " missing or ambiguous main push for " + sha);
    if (["queued", "in_progress", "waiting", "pending", "requested"].includes(run.status)) {
      pending.push(file);
      continue;
    }
    if (run.status !== "completed" || run.conclusion !== "success")
      throw new Error(file + " did not pass for " + sha);
    const { jobs, total_count } = await read(
      `actions/runs/${run.id}/attempts/${run.run_attempt}/jobs?per_page=100`,
    );
    if (total_count !== jobs.length) throw new Error("Incomplete job evidence for " + file);
    for (const name of names) {
      const matches = jobs.filter((job) => job.name === name);
      if (
        matches.length !== 1 ||
        matches[0].head_sha !== sha ||
        matches[0].status !== "completed" ||
        matches[0].conclusion !== "success"
      )
        throw new Error(file + " missing successful " + name);
    }
    console.log(file, run.id, run.run_attempt, sha);
  }
  if (ref === "refs/heads/main" && (await read("commits/main")).sha !== sha)
    throw new Error("Superseded main revision");
  if (pending.length) throw new Pending("Awaiting " + pending.join(", "));
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const {
    GITHUB_API_URL,
    GITHUB_REPOSITORY,
    GITHUB_SHA,
    GITHUB_REPOSITORY_ID,
    GITHUB_REF,
    GH_TOKEN,
  } = process.env;
  const read = async (path) => {
    const response = await fetch(`${GITHUB_API_URL}/repos/${GITHUB_REPOSITORY}/${path}`, {
      headers: { Authorization: "Bearer " + GH_TOKEN },
      signal: AbortSignal.timeout(15000),
    });
    if (!response.ok) throw new Error("Verification API returned " + response.status);
    return response.json();
  };
  for (let attempt = 0; ; attempt++) {
    try {
      await verifyPromotion(read, {
        sha: GITHUB_SHA,
        ref: GITHUB_REF,
        repoId: Number(GITHUB_REPOSITORY_ID),
      });
      break;
    } catch (error) {
      if (!(error instanceof Pending) || attempt >= 90) throw error;
      console.log(error.message);
      await delay(60000);
    }
  }
}

import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync, renameSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { setTimeout as pause } from "node:timers/promises";
import { collect, read, submit } from "./ci-repair-learning.mjs";

// The receipt journal is local to the operator and tenant. A lost HTTP reply
// needs reconciliation before retrying a potentially successful insertion.
export async function admit(lessons, env) {
  if (env.GITHUB_ACTIONS || !env.HSM_CI_JOURNAL || !env.HSM_COMPANY_ID || !env.HSM_CI_MEMORY_TOKEN)
    throw Error("Local CI memory settings required");
  const root = env.HSM_CI_JOURNAL;
  mkdirSync(root, { recursive: true, mode: 0o700 });
  const receipts = [];
  for (const lesson of lessons) {
    if (!lesson.attempts.length && lesson.latest.result !== "failure") continue;
    const key = createHash("sha256")
      .update(
        JSON.stringify([
          new URL(env.HSM_COMPANY_API_BASE).origin,
          env.HSM_COMPANY_ID,
          lesson.latest.run,
          lesson.latest.attempt,
          lesson.key,
        ]),
      )
      .digest("hex");
    const path = join(root, key + ".json");
    try {
      writeFileSync(
        path,
        JSON.stringify({ state: "sending", run: lesson.latest.run, key: lesson.key }),
        { flag: "wx", mode: 0o600 },
      );
    } catch (e) {
      if (e.code !== "EEXIST") throw e;
      const prior = JSON.parse(readFileSync(path, "utf8"));
      if (!["pending", "stored"].includes(prior.state) || !prior.id)
        throw Error("Reconcile interrupted Company OS admission " + key);
      receipts.push(prior);
      continue;
    }
    const receipt = await submit(lesson, env);
    writeFileSync(path + ".tmp", JSON.stringify(receipt), { flag: "wx", mode: 0o600 });
    renameSync(path + ".tmp", path);
    receipts.push(receipt);
  }
  return receipts;
}

export async function ingest(mode) {
  if (!["--inspect", "--once", "--watch"].includes(mode) || process.env.GITHUB_ACTIONS)
    throw Error("Local usage: --inspect | --once | --watch");
  let seen;
  do {
    const runs = read(
      "/actions/workflows/full-suite.yml/runs?event=push&branch=main&status=completed&per_page=20",
    ).workflow_runs;
    const eligible = runs.filter((r) => ["failure", "success"].includes(r.conclusion));
    if (!eligible.length) throw Error("No completed main evidence");
    if (seen && !eligible.some((r) => seen.has(r.id)))
      throw Error("Verification history gap; review missed runs");
    const pending = seen
      ? eligible.filter((r) => (seen.get(r.id) ?? 0) < r.run_attempt).reverse()
      : eligible.slice(0, 1);
    for (const run of pending) {
      const reports = collect(process.cwd(), run.id, run.run_attempt);
      const receipts = mode === "--inspect" ? [] : await admit(reports, process.env);
      console.log(
        JSON.stringify({
          run: run.id,
          attempt: run.run_attempt,
          observations: reports.length,
          repairs: reports.filter((r) => r.attempts.length).length,
          receipts,
        }),
      );
    }
    seen = new Map(eligible.map((r) => [r.id, r.run_attempt]));
    if (mode === "--watch") await pause(60000);
  } while (mode === "--watch");
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)
  await ingest(process.argv[2]);

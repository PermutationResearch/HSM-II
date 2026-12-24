#!/usr/bin/env node
// Measures search on the repository's own history: does a commit's subject find
// a file that the commit changed? Answers come from Git, so there are many of
// them, but subjects use the code's own words; `run.mjs` asks in plain language.
//   node bench/code-index/history.mjs --bin PATH --repo CHECKOUT [--folder src] [--take 240] [--out results.json]
import { execFileSync } from "node:child_process";
import { existsSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";

const { values } = parseArgs({
  options: {
    bin: { type: "string", default: "code-index" },
    repo: { type: "string", default: "." },
    folder: { type: "string", default: "src" },
    take: { type: "string", default: "240" },
    out: { type: "string" },
  },
});
const repo = resolve(values.repo);
const run = (bin, args) =>
  execFileSync(bin, args, { cwd: repo, encoding: "utf8", maxBuffer: 1 << 28 });

const seen = new Set();
const questions = [];
const log = run("git", ["log", "--no-merges", "--name-only", "--format=%x01%s", "-n", "4000"]);
for (const commit of log.split("\x01").slice(1)) {
  const [subject, ...changed] = commit.trim().split("\n").filter(Boolean);
  const text = subject.replace(/^\w+(\([^)]*\))?!?:\s*/, "");
  const files = changed.filter(
    (file) => file.startsWith(`${values.folder}/`) && existsSync(join(repo, file)),
  );
  // A commit that touched many files says little about any one of them.
  if (!files.length || files.length > 4 || changed.length > 12) continue;
  if (text.split(/\s+/).length < 4 || seen.has(text)) continue;
  seen.add(text);
  questions.push({ text, files });
}
questions.length = Math.min(questions.length, Number(values.take));

const modes = {};
for (const mode of ["keyword", "vector", "hybrid"]) {
  const ranks = questions.map(({ text, files }) => {
    const reply = JSON.parse(
      run(values.bin, [
        "search",
        "--mode",
        mode,
        "--path",
        values.folder,
        "--limit",
        "100",
        "--json",
        "--",
        text,
      ]),
    );
    if (reply.note) throw new Error(`${mode}: ${reply.note}`);
    const found = [...new Set(reply.hits.map((hit) => hit.path))];
    return found.findIndex((file) => files.includes(file)) + 1;
  });
  const recall = (k) => ranks.filter((rank) => rank > 0 && rank <= k).length;
  modes[mode] = {
    recall_at_1: recall(1),
    recall_at_5: recall(5),
    recall_at_10: recall(10),
    mrr: Number(
      (ranks.reduce((sum, rank) => sum + (rank ? 1 / rank : 0), 0) / ranks.length).toFixed(3),
    ),
  };
}
const result = {
  questions: questions.length,
  commit: run("git", ["rev-parse", "HEAD"]).trim(),
  folder: values.folder,
  modes,
};
if (values.out) writeFileSync(values.out, `${JSON.stringify(result, null, 1)}\n`);
console.log(`${questions.length} questions`);
console.table(modes);

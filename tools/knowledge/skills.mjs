// Read an offline JSON export from scripts/ci-repair-learning.mjs --skills.
// Reports carry private references. Construct every line from validated fields.
import { lstatSync, readFileSync, realpathSync } from "node:fs";
import { isAbsolute, resolve } from "node:path";

const statuses = new Set(["proposed", "verified", "promoted", "rejected", "rolled_back"]);
const actions = new Set([
  "request_rerun",
  "verify",
  "review",
  "await_activation",
  "investigate",
  "review_rollback",
  "retain",
  "observe",
  "stop",
]);

function summary({ status, digest, generation, counterexamples, confidence, action }) {
  if (
    !statuses.has(status) ||
    !actions.has(action) ||
    typeof digest !== "string" ||
    !/^[a-f0-9]{64}$/.test(digest) ||
    !Number.isSafeInteger(generation) ||
    generation < 0 ||
    !Array.isArray(counterexamples)
  ) {
    throw new Error("Invalid selected HSM skill report");
  }
  const lines = [
    "## Generation " + generation,
    "Status " + status,
    "SHA-256 " + digest,
    "Counterexamples " + counterexamples.length,
  ];
  if (Number.isFinite(confidence) && confidence >= 0 && confidence <= 1) {
    lines.push("Confidence " + confidence);
  }
  lines.push("Suggested action " + action);
  return lines.join("\n");
}

export function skillPages(file, slugs) {
  if (
    !Array.isArray(slugs) ||
    !slugs.length ||
    slugs.length > 128 ||
    new Set(slugs).size !== slugs.length ||
    slugs.some((slug) => typeof slug !== "string" || !/^[a-z0-9][a-z0-9_-]{0,95}$/.test(slug))
  ) {
    throw new Error("Select 1 to 128 distinct HSM skill slugs");
  }
  if (
    typeof file !== "string" ||
    !isAbsolute(file) ||
    file.split("/").includes("..") ||
    realpathSync.native(file) !== resolve(file)
  ) {
    throw new Error("Expected a canonical absolute HSM skill report path without symlinks");
  }
  const info = lstatSync(file);
  if (!info.isFile() || info.size > 8 * 1024 * 1024) {
    throw new Error("Expected a regular HSM skill report no larger than 8 MiB");
  }
  const bytes = readFileSync(file);
  let records;
  try {
    records = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
  } catch {
    throw new Error("Invalid HSM skill report JSON");
  }
  if (!Array.isArray(records)) throw new Error("Expected an array of HSM skill reports");

  // One slug can have several historical promotions. Keep each generation
  // separate without inferring which promotion is active or trusted.
  const groups = new Map(slugs.map((slug) => [slug, []]));
  for (const record of records) {
    const group = groups.get(record?.skill);
    if (group) group.push(summary(record));
  }
  return slugs.map((slug) => {
    const entries = groups.get(slug);
    if (!entries.length) throw new Error("Missing selected HSM skill report for " + slug);
    const title = "Skill " + slug;
    const markdown =
      [
        "# " + title,
        "Snapshot for review only. This report grants no trust or permissions.",
        ...entries,
      ].join("\n\n") + "\n";
    return { route: "/skills/" + slug, title, markdown };
  });
}

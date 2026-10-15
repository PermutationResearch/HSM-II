#!/usr/bin/env node
// Generate docs/company-os/optchat.v1.conformance.json from the JS reference
// memory (services/companyos-durable/memory.mjs). Every OptChat port replays
// the fixture: the ranking cases against its due-pair function, the scenario
// step by step against its view, byte count and batch target.
//
//   node scripts/optchat-conformance-fixture.mjs           # print the fixture
//   node scripts/optchat-conformance-fixture.mjs --write   # rewrite the file
//
// The JS conformance test regenerates the fixture and compares it to the file,
// so the reference and the shared expectations cannot drift apart.
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Memory } from "../services/companyos-durable/memory.mjs";
import { mostDuePair } from "../services/companyos-durable/memory-core.mjs";

export const FIXTURE_PATH = join(dirname(fileURLToPath(import.meta.url)), "..", "docs", "company-os", "optchat.v1.conformance.json");

const LIMITS = { node: 32, view: 160 };
const MESSAGES = 32;
/**
 * Parents are built in bursts every PARENT_BURST messages and only up to
 * BURST_LEVEL, so a batch runs out of built parents, stays active and resumes
 * after a later build. The last message builds every remaining parent.
 */
const PARENT_BURST = 8;
const BURST_LEVEL = 2;

/** Ranking cases: `[level, index]` parts, every parent built, expected most-due pair index. */
const RANKING = [
  // The published near-tie: first-message ranking picks index 0, last-message ranking index 2.
  { name: "near-tie", total: 10, view: [[2, 0], [2, 1], [0, 8], [0, 9]] },
  { name: "equal pairs go to the oldest", total: 4, view: [[0, 0], [0, 1], [0, 2], [0, 3]] },
  { name: "a higher level waits longer", total: 16, view: [[2, 0], [2, 1], [1, 4], [1, 5], [0, 12], [0, 13], [0, 14], [0, 15]] },
  { name: "no sibling pair", total: 7, view: [[2, 0], [1, 2], [0, 6]] },
  { name: "misaligned neighbours are not siblings", total: 6, view: [[0, 0], [1, 0], [1, 1], [0, 5]] },
];

function rankingCases() {
  return RANKING.map(({ name, total, view }) => ({
    name,
    total,
    view,
    expected: mostDuePair(view.map(([l, i]) => ({ l, i })), total, () => true),
  }));
}

/** A message too long to be its own summary line, so every leaf is an explicit build. */
const messageText = (k) => `message ${k} ${"x".repeat(LIMITS.node)}`;

function scenario() {
  const dir = mkdtempSync(join(tmpdir(), "optchat-conformance-"));
  const memory = Memory.open(join(dir, "memory.sqlite"), {
    summarize: async () => { throw new Error("the conformance scenario builds every node explicitly"); },
    limits: LIMITS,
    now: () => new Date(0),
  });
  // No compressor scheduling: the scenario's builds are the only builds.
  memory.pump = () => {};
  const steps = [];
  const record = (step) => steps.push({
    ...step,
    view: memory.view.map(({ l, i }) => [l, i]),
    bytes: memory.viewBytes(),
    target: memory.viewTarget ?? null,
  });
  try {
    for (let k = 0; k < MESSAGES; k++) {
      const text = messageText(k);
      memory.append([{ kind: "user", text }]);
      record({ append: { kind: "user", text } });
      memory.save(0, k, `s${k}`);
      record({ build: [0, k, `s${k}`] });
      const last = k === MESSAGES - 1;
      if (k % PARENT_BURST !== PARENT_BURST - 1 && !last) continue;
      for (let l = 1; 2 ** l <= memory.count && (last || l <= BURST_LEVEL); l++) {
        for (let i = 0; (i + 1) * 2 ** l <= memory.count; i++) {
          if (memory.built(l, i) || !memory.built(l - 1, 2 * i) || !memory.built(l - 1, 2 * i + 1)) continue;
          memory.save(l, i, `p${l}.${i}`);
          record({ build: [l, i, `p${l}.${i}`] });
        }
      }
    }
  } finally {
    memory.close();
    rmSync(dir, { recursive: true, force: true });
  }
  return { limits: { node_bytes: LIMITS.node, view_bytes: LIMITS.view }, steps };
}

export function generate() {
  return {
    schema: "hsm.company_os.optchat_conformance.v1",
    algorithm: "optchat-binary-v1",
    generated_by: "scripts/optchat-conformance-fixture.mjs from services/companyos-durable/memory-core.mjs",
    rules: {
      ranking: "due = (T - last) / 2^l with last = (i + 2) * 2^l - 1; strictly greater wins, so ties go to the oldest pair; -1 when no adjacent sibling pair has a built parent",
      view_bytes: "14 bytes for \"<chat>\\n</chat>\" plus, per view line, the UTF-8 bytes of `${start}+${2^l}|${flat(text)}\\n`; an unbuilt line counts the unbuilt placeholder",
      batch: "when the view exceeds view_bytes and every line is built, target = view_bytes / 2; merge the most due built pair while the view exceeds the target; the target stays active only while the view still exceeds it and some sibling pair exists",
      parts: "[level, index]",
      steps: "append adds one message with no summary; build stores node [level, index] with the given text; after each step the port's view, byte count and batch target (null when inactive) must equal the step's",
    },
    ranking: rankingCases(),
    scenario: scenario(),
  };
}

/** Readable and diffable: one ranking case or scenario step per line. */
export function serialize(fixture) {
  const { ranking, scenario: { limits, steps }, ...head } = fixture;
  const lines = Object.entries(head).map(([key, value]) => `  ${JSON.stringify(key)}: ${JSON.stringify(value, null, 1).replace(/\n\s*/g, " ")},`);
  lines.push(`  "ranking": [\n${ranking.map((item) => `    ${JSON.stringify(item)}`).join(",\n")}\n  ],`);
  lines.push(`  "scenario": {\n    "limits": ${JSON.stringify(limits)},\n    "steps": [\n${steps.map((step) => `      ${JSON.stringify(step)}`).join(",\n")}\n    ]\n  }`);
  return `{\n${lines.join("\n")}\n}\n`;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const text = serialize(generate());
  if (process.argv.includes("--write")) writeFileSync(FIXTURE_PATH, text);
  else process.stdout.write(text);
}

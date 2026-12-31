import assert from "node:assert/strict";
import {
  mkdtempSync,
  realpathSync,
  rmSync,
  symlinkSync,
  truncateSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { skillPages } from "./skills.mjs";

const row = {
  skill: "repair-build",
  status: "promoted",
  digest: "a".repeat(64),
  generation: 2,
  counterexamples: ["private-trace-1", "private-trace-2"],
  confidence: 0.25,
  action: "investigate",
};

function fixture(t, records = [row]) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "knowledge-skills-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const file = join(root, "skills.json");
  writeFileSync(file, JSON.stringify(records));
  return file;
}

test("only selected skill review metadata leaves the report", (t) => {
  const file = fixture(t, [
    { ...row, skill: "unselected" },
    {
      ...row,
      source: "private-source",
      promotion_id: "private-id",
      plan: [{ action: "private-plan" }],
      regression_cases: ["private-prompt"],
      repair_evidence: [{ repair_ref: "private-repair" }],
      evidence_tasks: ["private-task"],
      measurements: { private: "private-cost" },
      recurrences: 100,
    },
  ]);
  const pages = skillPages(file, [row.skill]);
  assert.equal(pages.length, 1);
  assert.equal(pages[0].route, "/skills/repair-build");
  assert.equal(pages[0].title, "Skill repair-build");
  const text = pages[0].markdown;
  assert.match(text, /Snapshot for review only/);
  assert.match(
    text,
    /Generation 2\nStatus promoted\nSHA-256 a{64}\nCounterexamples 2\nConfidence 0.25\nSuggested action investigate/,
  );
  assert.doesNotMatch(JSON.stringify(pages), /private|unselected|100/);
});

test("all requested skills appear in selection order with historical generations separate", (t) => {
  const file = fixture(t, [
    { ...row, generation: 1, status: "rolled_back", action: "stop", confidence: 0 },
    {
      ...row,
      skill: "new_skill",
      status: "verified",
      action: "await_activation",
      confidence: undefined,
    },
    row,
  ]);
  const [first, second] = skillPages(file, ["new_skill", row.skill]);
  assert.equal(first.route, "/skills/new_skill");
  assert.doesNotMatch(first.markdown, /Confidence/);
  assert.match(
    second.markdown,
    /Generation 1[\s\S]+Confidence 0\nSuggested action stop[\s\S]+Generation 2/,
  );
});

test("unsafe or absent selections, unsupported states and arbitrary action text fail closed", (t) => {
  const file = fixture(t);
  for (const slugs of [
    null,
    [],
    [row.skill, row.skill],
    ["../outside"],
    ["secret\npath"],
    ["UPPER"],
    ["a".repeat(97)],
  ]) {
    assert.throws(() => skillPages(file, slugs), /slugs/);
  }
  assert.throws(() => skillPages(file, [row.skill, "missing"]), /Missing/);
  for (const patch of [
    { status: "active" },
    { action: "private-text" },
    { digest: [row.digest] },
    { digest: "# arbitrary" },
    { generation: -1 },
    { generation: 1.5 },
    { counterexamples: "private" },
  ]) {
    writeFileSync(file, JSON.stringify([{ ...row, ...patch }]));
    assert.throws(
      () => skillPages(file, [row.skill]),
      /^Error: Invalid selected HSM skill report$/,
    );
  }
});

test("confidence appears only for numbers between zero and one inclusive", (t) => {
  const file = fixture(
    t,
    [1, -1, 1.01, null, "private", [1]].map((confidence) => ({ ...row, confidence })),
  );
  const [page] = skillPages(file, [row.skill]);
  assert.deepEqual(page.markdown.match(/Confidence .+/g), ["Confidence 1"]);
});

test("only bounded canonical regular UTF-8 JSON array files are accepted", (t) => {
  const file = fixture(t, row);
  const read = (path = file) => skillPages(path, [row.skill]);
  assert.throws(() => read(), /array/);
  assert.throws(() => read("skills.json"), /absolute/);
  assert.throws(() => read(join(file, "..")), /regular/);
  symlinkSync(file, file + ".link");
  assert.throws(() => read(file + ".link"), /symlinks/);
  for (const data of ["private-malformed", Buffer.from([0xff])]) {
    writeFileSync(file, data);
    assert.throws(() => read(), /^Error: Invalid HSM skill report JSON$/);
  }
  truncateSync(file, 8 * 1024 * 1024 + 1);
  assert.throws(() => read(), /8 MiB/);
});

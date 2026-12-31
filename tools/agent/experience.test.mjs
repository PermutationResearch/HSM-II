import assert from "node:assert/strict";
import test from "node:test";
import { server } from "./hands-bench.mjs";
import { copyFileSync, readFileSync, writeFileSync, mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";

function profile(t) {
  const home = mkdtempSync(join(tmpdir(), "agent-experience-"));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const dir = join(home, ".local/bin/.blood-knowledge");
  mkdirSync(dir, { recursive: true });
  copyFileSync(
    process.env.EXPERIENCE_HELPER ??
      fileURLToPath(new URL("../knowledge/experience.py", import.meta.url)),
    join(dir, "experience.py"),
  );
  return home;
}

test("Agent offers proposal and replay but cannot bless its own work", async (t) => {
  const s = server(t, [], {
    env: { HOME: profile(t) },
    settings: { autolearn: { enabled: true } },
  });
  const names = (await s.raw("tools/list", {})).tools.map((x) => x.name);
  assert.ok(names.includes("experience"));
  assert.ok(names.includes("repair"));
  const invoke = async (action, data = {}) => {
    const r = await s.call("experience", { action, ...data });
    assert.equal(r.bad, false, r.text);
    return JSON.parse(r.text);
  };
  assert.deepEqual((await invoke("list")).active, []);
  assert.deepEqual(await invoke("outcomes"), []);
  const review = await invoke("list");
  assert.deepEqual(review.followups, []);
  assert.deepEqual(review.trends, []);
  const proposal = await invoke("propose", {
    name: "tax",
    lesson: "Check the unit before conversion.",
  });
  assert.equal(proposal.status, "pending");
  for (const action of ["approve", "review", "use", "revoke", "rollback"])
    assert.equal(
      (await s.call("experience", { action, version: proposal.version })).bad,
      true,
      action,
    );
  const r = await s.call("learn", { memory: "Check decimal places." });
  assert.equal(r.bad, false, r.text);
  assert.equal(JSON.parse(r.text).status, "pending");
  const after = await invoke("list");
  assert.equal(after.proposals.length, 2);
  assert.deepEqual(after.active, []);
});

test("isolated projects omit the project learning tool", async (t) => {
  const s = server(t, [], { env: { HOME: profile(t), AGENT_PROJECT_MODE: "isolated" } });
  assert.ok(!(await s.raw("tools/list", {})).tools.some((x) => x.name === "experience"));
  assert.ok((await s.call("experience", { action: "list" })).bad);
});

test("a repair call cannot supply its own edit or replace denied edit permission", async (t) => {
  const s = server(t, ["--tools=experience,read,repair"], { env: { HOME: profile(t) } });
  const file = join(s.src, "test.txt");
  writeFileSync(file, "before\n");
  assert.equal((await s.call("read", { path: "test.txt" })).bad, false);
  const r = await s.call("repair", { path: "test.txt", old: "before", new: "after" });
  assert.equal(r.bad, true, r.text);
  assert.match(r.text, /permission|edit|tool/i);
  assert.equal(readFileSync(file, "utf8"), "before\n");
});

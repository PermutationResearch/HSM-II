import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

import { buildAgentPixelScene } from "../app/lib/agent-pixels.ts";
import {
  findBestTaskForPersona,
  isPersonaWorking,
  ownerDisplayName,
  ownerMatchesPersona,
  rosterAgentForOwner,
} from "../app/lib/task-owner.ts";

const AGENTS = [
  { id: "6f1c2a7e-0b8d-4c55-9a4e-1d2f3a4b5c6d", name: "clara" },
  { id: "0a9b8c7d-6e5f-4a3b-8c2d-1e0f9a8b7c6d", name: "Researcher" },
];
const CLARA_ID = AGENTS[0].id;

test("an owner stored as a roster agent ID displays as that agent's name", () => {
  assert.equal(ownerDisplayName(CLARA_ID, AGENTS), "clara");
  assert.equal(ownerDisplayName(CLARA_ID.toUpperCase(), AGENTS), "clara");
});

test("a legacy name owner and an unknown owner display unchanged", () => {
  assert.equal(ownerDisplayName("clara", AGENTS), "clara");
  assert.equal(ownerDisplayName(" ops-lead ", AGENTS), "ops-lead");
  assert.equal(ownerDisplayName(CLARA_ID, []), CLARA_ID, "no roster yet: show the stored ref");
  assert.equal(ownerDisplayName("  ", AGENTS), null);
  assert.equal(ownerDisplayName(null, AGENTS), null);
});

test("an ID owner matches its agent's persona; a name owner matches without a roster", () => {
  assert.ok(ownerMatchesPersona(CLARA_ID, "clara", AGENTS));
  assert.ok(!ownerMatchesPersona(CLARA_ID, "Researcher", AGENTS));
  assert.ok(ownerMatchesPersona("researcher", "Researcher", []));
  assert.ok(!ownerMatchesPersona(CLARA_ID, "clara", []), "an ID resolves only through the roster");
  assert.ok(!ownerMatchesPersona("", "clara", AGENTS));
});

test("an ID reference wins over a name that happens to equal another agent's ID", () => {
  const shadow = [{ id: "x-1", name: CLARA_ID }, ...AGENTS];
  assert.equal(rosterAgentForOwner(CLARA_ID, shadow)?.name, "clara");
});

test("the agent's best task includes tasks whose owner is stored as its roster ID", () => {
  const tasks = [
    { id: "t-old", state: "todo", owner_persona: "clara", run: { updated_at: "2026-10-01T00:00:00Z" } },
    { id: "t-new", state: "todo", owner_persona: CLARA_ID, run: { updated_at: "2026-10-05T00:00:00Z" } },
    { id: "t-other", state: "todo", owner_persona: AGENTS[1].id, run: { updated_at: "2026-10-06T00:00:00Z" } },
  ];
  assert.equal(findBestTaskForPersona(tasks, "clara", AGENTS), "t-new", "most recent ID-owned task wins");
  assert.equal(findBestTaskForPersona(tasks.slice(1, 2), "clara", AGENTS), "t-new", "ID-only ownership is found");
  assert.equal(findBestTaskForPersona(tasks.slice(1, 2), "clara", []), null, "an ID resolves only through the roster");
  assert.equal(findBestTaskForPersona(tasks, "  ", AGENTS), null);
});

test("an agent is working when its ID-owned task is running, in progress, or checked out by its ID", () => {
  assert.ok(isPersonaWorking([{ id: "a", state: "in_progress", owner_persona: CLARA_ID }], "clara", AGENTS));
  assert.ok(isPersonaWorking([{ id: "b", state: "todo", owner_persona: CLARA_ID, run: { status: "running" } }], "clara", AGENTS));
  assert.ok(isPersonaWorking([{ id: "c", state: "todo", checked_out_by: CLARA_ID }], "clara", AGENTS));
  assert.ok(!isPersonaWorking([{ id: "d", state: "todo", owner_persona: CLARA_ID }], "clara", AGENTS), "idle task");
  assert.ok(!isPersonaWorking([{ id: "e", state: "in_progress", owner_persona: CLARA_ID }], "Researcher", AGENTS));
});

test("the pixel office assigns an ID-owned task to its agent and labels it with the agent's name", () => {
  const scene = buildAgentPixelScene({
    agents: AGENTS.map((agent) => ({ ...agent, company_id: "c1", role: "agent", status: "active" })),
    tasks: [{ id: "t1", title: "Draft launch note", state: "in_progress", owner_persona: CLARA_ID }],
  });
  const clara = scene.agents.find((agent) => agent.name === "clara");
  assert.equal(scene.tasks[0].owner, "clara");
  assert.equal(clara?.activeTaskCount, 1, "ID-owned task counts toward its agent");
  assert.equal(clara?.lane, "running");
});

// The readers that show or filter task owners must go through the resolver;
// rendering `owner_persona` raw shows a UUID for every Zeron group task.
const READERS = [
  "app/components/TaskListPanel.tsx",
  "app/components/OrchestrationPanels.tsx",
  "app/components/console/AgentWorkspaceTaskHistory.tsx",
  "app/classic/page.tsx",
  "app/components/console/WorkspaceRightRail.tsx",
  "app/workspace/together/page.tsx",
];
const CONSOLE_ROOT = resolve(process.env.TASK_OWNER_READERS_ROOT ?? resolve(import.meta.dirname, ".."));

for (const reader of READERS) {
  test(`${reader} resolves owner_persona through the roster`, () => {
    const source = readFileSync(resolve(CONSOLE_ROOT, reader), "utf8");
    assert.match(source, /from "(@\/app|\.\.)\/lib\/task-owner"/, "imports the owner resolver");
    assert.doesNotMatch(source, /\{t\.owner_persona\}/, "renders owner_persona raw");
    assert.doesNotMatch(source, /\{t\.owner_persona \|\| "unassigned"\}/, "renders owner_persona raw");
    assert.doesNotMatch(source, /\(t\.owner_persona \?\? ""\)\.trim\(\) ===/, "matches owner by raw text only");
    assert.doesNotMatch(
      source,
      /\(t\.owner_persona \?\? (t\.checked_out_by \?\? )?""\)\.trim\(\)/,
      "keys or matches owner by raw text only",
    );
  });
}

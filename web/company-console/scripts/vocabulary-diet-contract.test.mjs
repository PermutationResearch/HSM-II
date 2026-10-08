import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");

function read(path) {
  return readFileSync(resolve(root, path), "utf8");
}

// Canonical vocabulary: work = "task", evidence = "receipt", automation = "daemon".
// These exact strings must never appear as user-facing navigation labels again.
// (Prose and code identifiers are out of scope — this guards what users read to
// orient themselves: nav labels, breadcrumbs, family tabs, and hub/directory links.)
const BANNED_LABELS = {
  work: ["Issues", "My work", "My Work", "Work packages", "Beads"],
  evidence: ["Results", "Verified runs", "Verified Runs", "Evidence log"],
  automation: ["Routines", "Workflows", "Flows", "Playbooks", "Automations", "Mission Control"],
};

function extractLabels(source) {
  return [...source.matchAll(/label:\s*"([^"]+)"/g)].map((m) => m[1]);
}

const SHELL_PATH = "app/components/console/ConsoleAppShell.tsx";
// WorkspaceHubLinks.tsx was the second source here. It rendered an always-on
// 13-link grid beneath the contextual family strip, so "All tasks", "Approvals"
// and "Your tasks" appeared twice on one screen. The grid is deleted and every
// link it held lives in WORKSPACE_SURFACE_DIRECTORY, which is inside the shell —
// so the shell is now the whole user-facing label surface.
const LABEL_SOURCES = [SHELL_PATH];

test("primary nav keeps the ordered operating loop and exactly three everyday shortcuts", () => {
  const shell = read(SHELL_PATH);
  const primary = /const WORKSPACE_NAV_PRIMARY[^=]*=\s*(\[[\s\S]*?\]);/.exec(shell)?.[1];
  assert.ok(primary, "the primary navigation declaration must be found");
  const items = [...primary.matchAll(/\{\s*href:\s*"([^"]+)",\s*label:\s*"([^"]+)"/g)]
    .map((match) => ({ href: match[1], label: match[2] }));
  const loop = ["Chat", "Work", "Proof", "Operate"];
  assert.deepEqual(items, [
    { href: "/workspace/start", label: "Chat" },
    { href: "/workspace/issues", label: "Work" },
    { href: "/workspace/beads", label: "Beads" },
    { href: "/workspace/quality", label: "Proof" },
    { href: "/workspace/agents", label: "Agents" },
    { href: "/workspace/credentials", label: "Connectors" },
    { href: "/workspace/operate", label: "Operate" },
  ], "the primary nav permits seven entries; new surfaces belong in the directory");
  assert.deepEqual(items.filter((item) => loop.includes(item.label)).map((item) => item.label), loop);
  assert.match(primary, /One task ledger/, "Work must retain the single task-ledger identity");
  assert.match(primary, /Task graph and ready work/, "Beads must describe a view of task work");
});

test("banned vocabulary synonyms stay banned except Beads on the exact task graph route", () => {
  for (const path of LABEL_SOURCES) {
    const source = read(path);
    const items = [...source.matchAll(/\{[^{}]*\blabel:\s*"([^"]+)"[^{}]*\}/g)]
      .map((match) => ({ label: match[1], href: /href:\s*"([^"]+)"/.exec(match[0])?.[1] }));
    assert.equal(items.length, extractLabels(source).length, "every quoted label must have an inspectable navigation owner");
    for (const item of items) {
      for (const [canon, banned] of Object.entries(BANNED_LABELS)) {
        if (item.label === "Beads" && item.href === "/workspace/beads") continue;
        assert.equal(banned.includes(item.label), false,
          `${path} labels a surface "${item.label}" — use canonical ${canon} vocabulary; Beads is only the /workspace/beads task graph`);
      }
    }
  }
});

test("every de-listed surface stays reachable via the Operate directory or a family tab", () => {
  const shell = read(SHELL_PATH);
  const reachable = [
    // Work family tabs
    "/workspace/issues",
    "/workspace/my-work",
    "/workspace/approvals",
    "/workspace/beads",
    // Proof family tabs
    "/workspace/quality",
    "/workspace/runs",
    "/workspace/trace",
    // Operate directory spot checks (one per section)
    "/workspace/dashboard",
    "/workspace/daemons",
    "/workspace/governance",
    "/workspace/agents",
    "/workspace/business-data",
    "/workspace/settings",
  ];
  for (const href of reachable) {
    assert.match(shell, new RegExp(href.replace(/\//g, "\\/")), `${href} lost its path back into the console`);
  }
  assert.match(shell, /WORKSPACE_SURFACE_DIRECTORY/, "surface directory must exist as the single source of truth");
  const operate = read("app/workspace/operate/page.tsx");
  assert.match(operate, /WORKSPACE_SURFACE_DIRECTORY/, "Operate hub must render the shared directory, not its own list");
  assert.match(operate, /data-operate-directory/, "Operate hub must use the flat control-plane directory");
  assert.doesNotMatch(operate, /rounded-2xl/, "Operate directory must not regress to nested card grids");
});

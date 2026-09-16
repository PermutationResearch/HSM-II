import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dirname, "..");
const REPO_ROOT = resolve(ROOT, "../..");

function read(path) {
  return readFileSync(resolve(ROOT, path), "utf8");
}

function readRepo(path) {
  return readFileSync(resolve(REPO_ROOT, path), "utf8");
}

test("Browser Agent Lab exposes a safe browser-local execution lane", () => {
  const page = read("app/workspace/browser-lab/page.tsx");
  const model = read("app/lib/browser-agent-lab.ts");
  const shell = read("app/components/console/ConsoleAppShell.tsx");

  assert.match(shell, /\/workspace\/browser-lab/, "workspace nav must expose Browser Agent Lab");
  assert.match(shell, /Browser Agent Lab/, "breadcrumbs must name Browser Agent Lab");
  assert.match(page, /data-testid="browser-agent-lab"/, "page must expose a stable browser-lab anchor");
  assert.match(page, /data-testid="browser-agent-lab-receipts"/, "page must expose receipt anchor");
  assert.match(page, /data-testid="browser-agent-lab-event-log"/, "page must expose event-log anchor");
  assert.match(page, /data-testid="browser-agent-capabilities"/, "page must expose the Chrome capability stack");
  assert.match(page, /localStorage/, "lab runs must resume from browser-local storage");
  assert.match(page, /restoreCheckpoint/, "lab must expose checkpoint restore");

  [
    "browser_workspace",
    "resumable_stream",
    "checkpoint",
    "policy_boundary",
    "reputation_boundary",
    "beads_task",
    "evidence",
    "learning",
  ].forEach((receipt) => assert.match(model, new RegExp(receipt), `missing receipt ${receipt}`));

  [
    "intent_captured",
    "policy_checked",
    "workspace_created",
    "checkpoint_created",
    "tool_started",
    "tool_finished",
    "evidence_attached",
    "bead_created",
    "learning_saved",
    "run_completed",
  ].forEach((event) => assert.match(model, new RegExp(event), `missing event ${event}`));

  assert.match(model, /browser-local only/i, "model must declare browser-local boundary");
  assert.match(page, /no connector secrets, no company writes, no trust promotion/i, "page must show safety boundary");
});

test("Chrome DevTools and Modern Web Guidance are governed Company OS capabilities", () => {
  const model = read("app/lib/browser-agent-lab.ts");
  const migration = readRepo("migrations/20260914040000__chrome_devtools_agent_capability.sql");
  const skill = readRepo("skills/modern-web-guidance/SKILL.md");

  ["chrome_devtools", "modern_web_guidance", "verified_web_loop"].forEach((capability) => {
    assert.match(model, new RegExp(capability), `missing browser capability ${capability}`);
  });

  assert.match(migration, /'chrome_devtools'/, "the MCP registry must seed Chrome DevTools");
  assert.match(migration, /'stdio', 'npx'/, "Chrome DevTools must use the bounded local stdio transport");
  assert.match(migration, /chrome-devtools-mcp@1\.9\.0/, "the executable package must be version-pinned");
  const chromeArgs = [
    "-y",
    "chrome-devtools-mcp@1.9.0",
    "--headless",
    "--isolated",
    "--no-performance-crux",
    "--no-usage-statistics",
    "--redact-network-headers",
  ];
  chromeArgs.slice(2).forEach(
    (flag) => assert.match(migration, new RegExp(flag), `missing privacy flag ${flag}`),
  );
  const descriptor = {
    registry_name: null,
    source_version: "1.9.0",
    transport: "stdio",
    endpoint_url: null,
    command: "npx",
    args: chromeArgs,
  };
  const canonicalDescriptor = Object.fromEntries(
    Object.keys(descriptor)
      .sort()
      .map((key) => [key, descriptor[key]]),
  );
  const sourceDigest = createHash("sha256").update(JSON.stringify(canonicalDescriptor)).digest("hex");
  assert.match(migration, new RegExp(`sha256:${sourceDigest}`), "the source digest must fence the exact stdio descriptor");
  assert.match(migration, /unvetted and\s+-- propose-only/s, "tool promotion must remain explicit");

  assert.match(skill, /name: modern-web-guidance/, "the guidance must be discoverable as a Company OS skill");
  assert.match(skill, /modern-web-guidance@0\.0\.188 search/, "guidance search must be version-pinned");
  assert.match(skill, /modern-web-guidance@0\.0\.188 retrieve/, "guidance retrieval must be version-pinned");
  assert.match(skill, /DISABLE_TELEMETRY=1/, "guidance queries must opt out of upstream telemetry");
});

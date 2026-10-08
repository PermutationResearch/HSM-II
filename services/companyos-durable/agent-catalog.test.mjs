import assert from "node:assert/strict";
import { test } from "node:test";
import { mkdtemp, mkdir, writeFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { loadAgentCatalog } from "./agent-catalog.mjs";
test("project catalog overrides globals and reads model, tool policy and delegation", async t => {
  const cwd = await mkdtemp(join(tmpdir(), "agents-")); t.after(() => rm(cwd, { recursive: true, force: true }));
  const global = join(cwd, "global"), local = join(cwd, ".pi/agents");
  await mkdir(global); await mkdir(local, { recursive: true });
  await writeFile(join(global, "reader.md"), "Global instructions");
  await writeFile(join(local, "reader.md"), '---\nname: Reader\nmodel: faux/model\ntools: [read, bash]\ndisallowedTools:\n  - bash\nallowed_subagents: [helper]\nmaxDepth: 2\n---\nProject instructions');
  const catalog = await loadAgentCatalog({ cwd, globalDirs: [global] });
  assert.deepEqual(catalog.get("reader"), { name: "Reader", instructions: "Project instructions", model: { provider: "faux", modelId: "model" }, tools: ["read", "bash"], disallowedTools: ["bash"], allowedSubagents: ["helper"], maxDepth: 2 });
});

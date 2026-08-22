import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { generateCapabilityGraph } from "./company-os-capability-graph.mjs";

const root = new URL("..", import.meta.url).pathname;

test("generated graph contains source-backed interface/provider/consumer rows", () => {
  const graph = generateCapabilityGraph(root);
  assert.equal(graph.schema, "hsm.company_os.capability_graph.v1");
  assert.ok(graph.source_revision.startsWith("sha256:"));
  assert.ok(graph.seams.length > 0);
  const turn = graph.seams.find((seam) => seam.interface === "TurnExecutor");
  assert.ok(turn, "TurnExecutor seam should be discoverable");
  assert.ok(turn.providers.some((provider) => provider.symbol.includes("ProviderTurnExecutor")));
  assert.ok(turn.consumers.some((consumer) => consumer.path.includes("hsm-agent-runtime")));
  const projection = graph.seams.find((seam) => seam.interface === "Projection");
  assert.ok(projection.providers.some((provider) => provider.symbol.includes("RunSummaryProjection")));
  assert.ok(Array.isArray(graph.diagnostics.duplicate_provider_interfaces));
  assert.ok(Array.isArray(graph.diagnostics.orphan_providers));
  assert.ok(graph.diagnostics.undocumented_interfaces.some((row) => row.interface === "CompactionGate"));
});

test("graph generation is deterministic and preserves provenance", () => {
  const first = generateCapabilityGraph(root);
  const second = generateCapabilityGraph(root);
  assert.deepEqual(first, second);
  const checkedIn = JSON.parse(
    readFileSync(new URL("../docs/company-os/capability-graph.v1.json", import.meta.url), "utf8"),
  );
  assert.deepEqual(checkedIn, first, "checked-in capability graph is stale; regenerate it");
  for (const seam of first.seams) {
    assert.ok(seam.source_files.length > 0);
    assert.ok(seam.authority_class);
    assert.ok(seam.effect_class);
    assert.ok(seam.transport);
  }
});

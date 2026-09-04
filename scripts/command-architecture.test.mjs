import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  buildArchitectureModel,
  renderArchitecture,
} from "./command-architecture.mjs";

test("architecture view derives ownership, dependency, risk, and usage", () => {
  const root = mkdtempSync(join(tmpdir(), "hsm-command-architecture-"));
  try {
    mkdirSync(join(root, "scripts"), { recursive: true });
    writeFileSync(join(root, "scripts", "wrapper"), "exec cargo run -p typed-package\n");
    const profile = {
      capability: "runtime-lifecycle",
      owner: "runtime",
      commands: ["unit", "contract", "integration", "e2e", "replay", "parity"].map((kind) => ({
        kind, argv: ["verify", kind], evidence: ["scripts/wrapper"],
      })),
    };
    const registry = {
      verification_profiles: [profile],
      commands: [{
        path: "scripts/wrapper",
        capability: "runtime-lifecycle",
        classification: "compatibility-wrapper",
        owner: "runtime",
        side_effects: ["external-system"],
        authority: "external-side-effect",
        receipt_schema: "none",
        migration: { status: "script-owned", typed_target: "crates/hsm-agent-runtime/src/lib.rs", parity_test: null },
        deprecation: { status: "frozen-compatibility", replacement: null },
        execution: [],
      }],
    };
    const model = buildArchitectureModel({
      root,
      registry,
      usage: [{
        legacy_path: "scripts/wrapper",
        invocations: 3,
        statuses: { succeeded: 2, refused: 1 },
        command_ids: ["example"],
      }],
    });

    assert.equal(model.capabilities[0].script_owned, 1);
    assert.equal(model.capabilities[0].missing_receipts, 1);
    assert.deepEqual(model.commands[0].inferred_dependencies, ["crates/hsm-agent-runtime"]);
    const first = renderArchitecture(model, "fixture");
    assert.equal(first, renderArchitecture(model, "fixture"));
    assert.match(first, /scripts\/wrapper/);
    assert.match(first, /\| 3 \| succeeded:2, refused:1 \|/);
    assert.match(first, /verify replay/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

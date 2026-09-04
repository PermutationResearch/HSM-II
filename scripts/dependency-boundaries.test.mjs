import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { checkDependencyBoundaries } from "./dependency-boundaries.mjs";

function fixture() {
  const root = mkdtempSync(join(tmpdir(), "hsm-dependency-boundaries-"));
  mkdirSync(join(root, "domain"), { recursive: true });
  mkdirSync(join(root, "runner"), { recursive: true });
  mkdirSync(join(root, "scripts"), { recursive: true });
  mkdirSync(join(root, "crates", "a", "src"), { recursive: true });
  mkdirSync(join(root, "crates", "b", "src"), { recursive: true });
  writeFileSync(join(root, "domain", "lib.rs"), "use crate::domain::policy;\n");
  writeFileSync(join(root, "runner", "lib.rs"), "use company_os_core::command_registry::CommandRegistry;\n");
  writeFileSync(join(root, "scripts", "wrapper.sh"), "exec company-os-command-runner\n");
  return root;
}

function config(wrapperDigest) {
  return {
    domain_import_rules: [{
      name: "domain",
      root: "domain",
      forbidden_imports: ["company_os_adapter"],
    }],
    public_import_rules: [{
      name: "runner",
      root: "runner",
      import_prefix: "company_os_core::",
      allowed_prefixes: ["company_os_core::command_registry"],
    }],
    production_roots: ["domain", "runner"],
    capability_roots: ["crates"],
    typed_wrapper_markers: { "scripts/wrapper.sh": ["company-os-command-runner"] },
    typed_wrapper_line_budgets: { "scripts/wrapper.sh": 3 },
    frozen_legacy_wrappers: [{ path: "scripts/old.sh", sha256: wrapperDigest, reason: "fixture" }],
  };
}

test("dependency checks accept clean public seams and typed wrappers", () => {
  const root = fixture();
  try {
    const result = checkDependencyBoundaries({
      root,
      registry: { commands: [{
        path: "scripts/wrapper.sh",
        classification: "compatibility-wrapper",
        migration: { status: "typed-implementation" },
      }] },
      config: config("0".repeat(64)),
    });
    assert.deepEqual(result.failures, []);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("dependency checks catch domain adapters, deep imports, test imports, and wrapper growth", () => {
  const root = fixture();
  try {
    writeFileSync(join(root, "domain", "bad.rs"), "use company_os_adapter::private;\n");
    writeFileSync(join(root, "runner", "bad.rs"), "use company_os_core::pack::private;\n");
    writeFileSync(join(root, "runner", "production.rs"), "use crate::tests::fixture;\n");
    writeFileSync(
      join(root, "crates", "a", "src", "bad.ts"),
      "import value from '../../b/src/private.js';\n",
    );
    writeFileSync(
      join(root, "scripts", "wrapper.sh"),
      "#!/bin/sh\n# business logic grew here\n# another branch\nexec company-os-command-runner\n",
    );
    const result = checkDependencyBoundaries({
      root,
      registry: { commands: [{
        path: "scripts/wrapper.sh",
        classification: "compatibility-wrapper",
        migration: { status: "typed-implementation" },
      }] },
      config: config("0".repeat(64)),
    });
    assert.equal(result.failures.length, 5);
    assert.deepEqual(result.failures.map((failure) => failure.rule).sort(), [
      "capability-public-seams-only",
      "domain",
      "production-does-not-import-test-code",
      "runner",
      "wrapper-dispatch-only",
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

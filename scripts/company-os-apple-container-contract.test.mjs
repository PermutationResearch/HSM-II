import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");

function read(path) {
  return readFileSync(resolve(root, path), "utf8");
}

test("Company OS exposes an Apple Container sandbox provider and execution tool", () => {
  const providerPath = "src/tools/apple_container_tool.rs";
  assert.ok(existsSync(resolve(root, providerPath)), "Apple Container tool module must exist");

  const provider = read(providerPath);
  const toolsMod = read("src/tools/mod.rs");

  assert.match(provider, /AppleContainerProvider/);
  assert.match(provider, /HSM_SANDBOX_PROVIDER/);
  assert.match(provider, /apple_container/);
  assert.match(provider, /company_sandbox_exec/);
  assert.match(provider, /container/);
  assert.match(provider, /run/);
  assert.match(provider, /--mount/);
  assert.match(provider, /--env/);
  assert.match(provider, /--network/);
  assert.match(provider, /--no-dns/);
  assert.match(provider, /timeout_ms/);
  assert.match(provider, /max_output_bytes/);
  assert.match(provider, /env_allowlist/);
  assert.match(provider, /tempdir|temp_dir/);
  assert.match(provider, /active_sandboxes/);

  assert.match(toolsMod, /pub mod apple_container_tool/);
  assert.match(toolsMod, /AppleContainerSandboxExecTool/);
});

test("ToolRegistry policy gates risky or low-reputation execution into Apple Container", () => {
  const registry = read("src/tools/registry.rs");

  assert.match(registry, /apple_container_sandbox_policy/);
  assert.match(registry, /HSM_SANDBOX_PROVIDER/);
  assert.match(registry, /company_sandbox_exec/);
  assert.match(registry, /low_reputation/);
  assert.match(registry, /RuntimeToolEffect::CodeExecution/);
  assert.match(registry, /requires Apple Container sandbox/);
});

test("Workspace UI surfaces active Apple Container sandboxes and install guidance", () => {
  const apiPath = "web/company-console/app/api/apple-container-sandboxes/route.ts";
  const panelPath = "web/company-console/app/components/console/AppleContainerSandboxPanel.tsx";
  assert.ok(existsSync(resolve(root, apiPath)), "sandbox status API route must exist");
  assert.ok(existsSync(resolve(root, panelPath)), "workspace sandbox panel must exist");

  const api = read(apiPath);
  const panel = read(panelPath);
  const runtime = read("web/company-console/app/workspace/runtime/page.tsx");

  assert.match(api, /container/);
  assert.match(api, /list/);
  assert.match(api, /--format/);
  assert.match(api, /logs/);
  assert.match(api, /HSM_SANDBOX_PROVIDER/);
  assert.match(api, /apple_container/);

  [
    "Active sandboxes",
    "Image",
    "Task",
    "Agent",
    "Logs",
    "Exit status",
    "brew install container",
    "brew install lazycontainer",
  ].forEach((needle) => assert.match(panel, new RegExp(needle)));

  assert.match(runtime, /AppleContainerSandboxPanel/);
});

test("Company OS documents Apple Container install and sandbox operating model", () => {
  const docPath = "docs/company-os/APPLE_CONTAINER_SANDBOX.md";
  assert.ok(existsSync(resolve(root, docPath)), "Apple Container sandbox doc must exist");
  const doc = read(docPath);

  [
    "brew install container",
    "brew install lazycontainer",
    "HSM_SANDBOX_PROVIDER=apple_container",
    "Run risky tools in isolated Linux containers",
    "temporary workspaces",
    "eval/harness runs reproducible",
    "without Docker Desktop",
    "low reputation",
    "OCI images",
  ].forEach((needle) => assert.match(doc, new RegExp(needle, "i")));
});

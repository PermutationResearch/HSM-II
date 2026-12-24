import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

const registryPath = new URL("../src/tools/registry.rs", import.meta.url);
const source = await readFile(registryPath, "utf8");

test("model-facing tool registry captures one immutable deployment profile", () => {
  assert.match(source, /model_tool_profile:\s*Option<CompanyOsDeploymentProfile>/);
  assert.match(source, /CompanyOsDeploymentProfile::from_environment\(\)\.ok\(\)/);
  assert.match(source, /model_tool_profile:\s*self\.model_tool_profile/);
});

test("discovery lookup schemas and execution share the regulated profile gate", () => {
  for (const method of ["get", "has", "list_tools", "get_schemas", "execute"]) {
    const signature = `pub ${method === "execute" ? "async " : ""}fn ${method}(`;
    const start = source.indexOf(signature);
    assert.notEqual(start, -1, `${method} must exist`);
    const body = source.slice(start, start + 1_800);
    // `execute` checks the credential boundary apart, to say why it refused.
    assert.match(
      body,
      method === "execute" ? /!self\.model_profile_permitted\(/ : /self\.model_tool_permitted\(/,
      `${method} must apply the immutable deployment-profile gate`,
    );
  }
});

test("denied direct execution returns before runtime activity or tool effects", () => {
  const executeStart = source.indexOf("pub async fn execute");
  const executeBody = source.slice(executeStart, source.indexOf("\n    }\n", executeStart));
  const denial = executeBody.indexOf("model_profile_permitted");
  assert.match(
    source,
    /fn model_tool_permitted[^}]*self\.model_profile_permitted\(tool_name\)\s*&&/,
    "listing must go through the same profile gate as execution",
  );
  const activity = executeBody.indexOf("RuntimeActivityLease::acquire");
  assert.ok(denial >= 0 && activity >= 0 && denial < activity);
  assert.match(executeBody, /Governed Analytics profile denied model tool/);
});

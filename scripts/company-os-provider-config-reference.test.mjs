import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { generateKeyPairSync, randomUUID, sign } from "node:crypto";
import {
  chmod,
  copyFile,
  mkdir,
  mkdtemp,
  readFile,
  rm,
  symlink,
  writeFile,
} from "node:fs/promises";
import { join, resolve } from "node:path";
import test from "node:test";
import { tmpdir } from "node:os";

const repository = resolve(import.meta.dirname, "..");
const brokerSource =
  process.env.COMPANY_OS_TEST_BROKER_SOURCE ||
  join(repository, "scripts/provider-broker-implementation");
async function fixture(run) {
  const home = await mkdtemp(join(tmpdir(), "zeron-provider-reference-"));
  try {
    const root = join(home, "frozen code"),
      scripts = join(root, "scripts"),
      config = join(root, ".env"),
      target = join(home, "existing provider.env"),
      executed = join(home, "must-not-execute");
    await mkdir(scripts, { recursive: true, mode: 0o700 });
    await copyFile(brokerSource, join(scripts, "provider-broker-implementation"));
    await writeFile(
      target,
      `OPENROUTER_API_KEY=synthetic-provider-key\nCOMPANY_OS_BROKER_ENV_FILE=/etc/passwd\nHSM_COMPANY_PRINCIPAL_TOKEN=must-not-import\nCOMPANY_OS_BROKER_PRINCIPAL=contradictory-authority\nCOMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL=contradictory-model\ntouch '${executed}'\n`,
      { mode: 0o600 },
    );
    await writeFile(config, `COMPANY_OS_BROKER_ENV_FILE='${target}'\n`, { mode: 0o600 });
    const env = { HOME: home, PATH: "/usr/local/bin:/usr/bin:/bin", TMPDIR: home };
    const invoke = (
      args = ["--readiness", "openrouter", "--model", "openrouter/fixture"],
      extra = {},
    ) =>
      spawnSync("/bin/bash", [join(scripts, "provider-broker-implementation"), ...args], {
        env: { ...env, ...extra },
        encoding: "utf8",
        timeout: 10000,
        maxBuffer: 512 * 1024,
      });
    await run({ home, root, scripts, config, target, executed, env, invoke });
    await assert.rejects(readFile(executed), { code: "ENOENT" });
  } finally {
    await rm(home, { recursive: true, force: true });
  }
}
test("env-cleared readiness uses the protected provider-config reference without executing config", () =>
  fixture(async ({ invoke }) => {
    const result = invoke();
    assert.equal(result.status, 0, result.stderr);
    const readiness = JSON.parse(result.stdout);
    assert.equal(readiness.status, "ready");
    assert.equal(readiness.model, "openrouter/fixture");
    assert.ok(!result.stdout.includes("synthetic-provider-key"));
  }));
test("explicit provider-config reference takes precedence over a malformed root pointer", () =>
  fixture(async ({ config, home, invoke }) => {
    await writeFile(config, "COMPANY_OS_BROKER_ENV_FILE=$(touch forbidden)\n");
    const explicit = join(home, "explicit.env");
    await writeFile(explicit, "", { mode: 0o600 });
    const result = invoke(undefined, { COMPANY_OS_BROKER_ENV_FILE: explicit });
    assert.equal(result.status, 0, result.stderr);
    assert.equal(JSON.parse(result.stdout).status, "login_required");
  }));
for (const bad of [
  "root-public",
  "root-symlink",
  "target-public",
  "target-symlink",
  "target-missing",
  "relative",
  "dynamic",
  "duplicate",
  "target-unowned",
  "empty",
]) {
  test(`refuse ${bad} provider config before readiness`, () =>
    fixture(async ({ home, config, target, invoke }) => {
      if (bad === "root-public") await chmod(config, 0o644);
      if (bad === "root-symlink") {
        const original = join(home, "pointer.env");
        await copyFile(config, original);
        await rm(config);
        await symlink(original, config);
      }
      if (bad === "target-public") await chmod(target, 0o644);
      if (bad === "target-symlink") {
        const original = join(home, "provider-original.env");
        await copyFile(target, original);
        await rm(target);
        await symlink(original, target);
      }
      if (bad === "target-missing") await rm(target);
      if (bad === "relative") await writeFile(config, "COMPANY_OS_BROKER_ENV_FILE=relative.env\n");
      if (bad === "dynamic")
        await writeFile(
          config,
          `COMPANY_OS_BROKER_ENV_FILE=$(touch '${join(home, "must-not-execute")}')\n`,
        );
      if (bad === "duplicate")
        await writeFile(
          config,
          `COMPANY_OS_BROKER_ENV_FILE='${target}'\nCOMPANY_OS_BROKER_ENV_FILE='${target}'\n`,
        );
      if (bad === "target-unowned")
        await writeFile(config, "COMPANY_OS_BROKER_ENV_FILE=/etc/passwd\n");
      if (bad === "empty") await writeFile(config, "COMPANY_OS_BROKER_ENV_FILE=''\n");
      const result = invoke();
      assert.equal(result.status, 78, result.stderr);
      assert.equal(result.stdout, "");
      assert.match(result.stderr, /provider config reference/);
    }));
}
test("ordinary default provider values remain supported without a pointer", () =>
  fixture(async ({ config, invoke }) => {
    await writeFile(config, "OPENROUTER_API_KEY=synthetic-default-key\n");
    const result = invoke();
    assert.equal(result.status, 0, result.stderr);
    assert.equal(JSON.parse(result.stdout).status, "ready");
  }));
async function grantContext({ home, root, scripts, env }) {
  const company = randomUUID(),
    run = randomUUID(),
    principal = "synthetic-worker",
    model = "openrouter/fixture";
  const claims = {
    schema: "hsm.company_os.run_capability_grant.v1",
    grant_id: randomUUID(),
    company_id: company,
    principal,
    role: "worker",
    run_id: run,
    provider: "openrouter",
    model,
    scopes: ["company_os:tasks"],
    mcp_tools: ["company_os_health"],
    workspace_roots: [root],
    command_prefixes: [],
    egress_domains: [],
    native_tools: [],
    allow_subagents: false,
    risk_ceiling: 0.5,
    issued_at_unix: Math.floor(Date.now() / 1000),
    expires_at_unix: Math.floor(Date.now() / 1000) + 300,
    delegable: false,
  };
  const { privateKey, publicKey } = generateKeyPairSync("ed25519"),
    payload = Buffer.from(JSON.stringify(claims));
  const granted = { ...env };
  for (const [key, value] of Object.entries({
    PROVIDER: "openrouter",
    COMPANY_ID: company,
    PRINCIPAL: principal,
    SCOPES: "company_os:tasks",
    RUN_ID: run,
    MODEL: model,
    HOST_MODEL_BINDING_SCHEMA: "hsm.company_os.host_model_binding.v1",
    HOST_MODEL_BINDING_PROVIDER: "openrouter",
    HOST_MODEL_BINDING_MODEL: model,
    HOST_MODEL_BINDING_SOURCE: "zeron_selected",
    HOST_MODEL_BINDING_AUTHORITY: "zeron",
    HOST_MODEL_BINDING_REFERENCE: run,
    HOST_MODEL_BINDING_FALLBACK_POLICY: "deny",
    HOST_MODEL_BINDING_EFFECTIVE_MODEL: model,
    RUN_GRANT: payload.toString("base64url"),
    RUN_GRANT_SIGNATURE: sign(
      null,
      Buffer.concat([Buffer.from("hsm.company_os.run_capability_grant.v1\0"), payload]),
      privateKey,
    ).toString("base64url"),
  }))
    granted["COMPANY_OS_BROKER_" + key] = value;
  granted.HSM_RUN_CAPABILITY_VERIFYING_KEY =
    "base64:" + publicKey.export({ type: "spki", format: "der" }).subarray(-32).toString("base64");
  const binding = join(home, "binding.env"),
    bearer = join(home, "bearer");
  await writeFile(
    binding,
    `HSM_COMPANY_ID=${company}\nHSM_PRINCIPAL_TOKEN=synthetic-task-token\n`,
    { mode: 0o600 },
  );
  await writeFile(bearer, "synthetic-transport-token", { mode: 0o600 });
  granted.HSM_COMPANY_OS_BINDING_FILE = binding;
  granted.HSM_COMPANY_API_BEARER_FILE = bearer;
  await writeFile(
    join(scripts, "company-os-resolve-binding.sh"),
    '#!/bin/bash\nprintf "%s\\n" "$HSM_COMPANY_OS_BINDING_FILE"\n',
    { mode: 0o700 },
  );
  return granted;
}
test("admitted provider receives provider key while file authority cannot change its immutable grant", () =>
  fixture(async (context) => {
    const env = await grantContext(context),
      peer = join(context.home, "hsm_acp");
    await writeFile(
      peer,
      "#!/usr/bin/env node\nconsole.log(JSON.stringify({keyPresent:!!process.env.OPENROUTER_API_KEY,principal:process.env.COMPANY_OS_BROKER_PRINCIPAL,model:process.env.COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL,authoritySecretPresent:!!process.env.HSM_COMPANY_PRINCIPAL_TOKEN}));\n",
      { mode: 0o700 },
    );
    env.COMPANY_OS_BROKER_HSM_ACP_EXECUTABLE = peer;
    const result = context.invoke(["--provider", "openrouter", "--protocol", "acp"], env);
    assert.equal(result.status, 0, result.stderr);
    assert.deepEqual(JSON.parse(result.stdout), {
      keyPresent: true,
      principal: "synthetic-worker",
      model: "openrouter/fixture",
      authoritySecretPresent: false,
    });
  }));
test("MCP sidecar ignores the provider pointer and reconstructs no provider secrets", () =>
  fixture(async (context) => {
    await writeFile(context.config, "COMPANY_OS_BROKER_ENV_FILE=$(touch forbidden)\n");
    const env = await grantContext(context),
      peer = join(context.home, "mcp-peer");
    await writeFile(
      peer,
      "#!/usr/bin/env node\nconsole.log(JSON.stringify({keyPresent:!!process.env.OPENROUTER_API_KEY,alternateKeyPresent:!!process.env.HSM_OPENROUTER_API_KEY}));\n",
      { mode: 0o700 },
    );
    env.COMPANY_OS_BROKER_MCP_SERVER_EXECUTABLE = peer;
    const result = context.invoke(["--mcp"], env);
    assert.equal(result.status, 0, result.stderr);
    assert.deepEqual(JSON.parse(result.stdout), { keyPresent: false, alternateKeyPresent: false });
  }));

import test from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, mkdir, writeFile, rm, readFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { resolve, dirname } from "node:path";
import { spawn } from "node:child_process";
import { collectProviderReadiness, discoverCodex } from "./company-os-provider-readiness.mjs";

const companyId = "083b7e62-ff0b-47aa-9c89-bf9e09ffd883";
const checkedAt = "2026-10-09T21:00:00Z";
const selection = {
  schema: "hsm.company_os.provider_selection.v1",
  company_id: companyId,
  harness: "omp",
  provider: "openai-codex",
  expected_account: "owner@example.com",
  model: "openai-codex/test-model",
};
const live = () => ({
  identity: { account: { type: "chatgpt", email: "owner@example.com" } },
  models: [{ id: "test-model", model: "test-model", hidden: false }],
  limits: { rateLimits: { primary: { usedPercent: 45 } } },
});
async function withSelection(work, value = selection) {
  const home = await mkdtemp(resolve(tmpdir(), "provider-readiness-"));
  try {
    await mkdir(resolve(home, "company-os-tenants"));
    await writeFile(
      resolve(home, "company-os-tenants", `${companyId}.provider.json`),
      JSON.stringify(value),
      { mode: 0o600 },
    );
    await work({ env: { HSM_COMPANY_OS_AUTH_HOME: home }, companyId, checkedAt });
  } finally {
    await rm(home, { recursive: true, force: true });
  }
}
test("live identity, selected model and current quota are separate from reply proof", async () =>
  withSelection(async (input) => {
    const result = await collectProviderReadiness({ ...input, discover: async () => live() });
    assert.equal(result.provider_account.status, "verified");
    assert.equal(result.model_access.status, "verified");
    assert.match(result.model_access.message, /successful reply remains unverified/);
  }));
test("wrong provider account refuses model verification even with a usable catalog", async () =>
  withSelection(async (input) => {
    const value = live();
    value.identity.account.email = "wrong@example.com";
    const result = await collectProviderReadiness({ ...input, discover: async () => value });
    assert.equal(result.provider_account.status, "failed");
    assert.equal(result.model_access.status, "failed");
    assert.doesNotMatch(JSON.stringify(result), /wrong@example.com/);
  }));
test("exhausted quota fails model access while keeping account identity verified", async () =>
  withSelection(async (input) => {
    const value = live();
    value.limits = { rateLimitsByLimitId: { codex: { secondary: { usedPercent: 100 } } } };
    const result = await collectProviderReadiness({ ...input, discover: async () => value });
    assert.equal(result.provider_account.status, "verified");
    assert.equal(result.model_access.status, "failed");
    assert.match(result.model_access.message, /exhausted/);
  }));
test("unsupported model fails despite a valid account and available quota", async () =>
  withSelection(async (input) => {
    const value = live();
    value.models = [{ model: "another-model", hidden: false }];
    assert.equal(
      (await collectProviderReadiness({ ...input, discover: async () => value })).model_access
        .status,
      "failed",
    );
  }));
test("provider refusal overrides non-exhausted displayed usage windows", async () =>
  withSelection(async (input) => {
    const value = live();
    value.limits.ordinaryUsageAllowed = false;
    assert.equal(
      (await collectProviderReadiness({ ...input, discover: async () => value })).model_access
        .status,
      "failed",
    );
  }));
test("missing quota evidence remains unknown, never inferred from catalog success", async () =>
  withSelection(async (input) => {
    const value = live();
    value.limits = null;
    assert.equal(
      (await collectProviderReadiness({ ...input, discover: async () => value })).model_access
        .status,
      "unknown",
    );
  }));
test("selection for a different company refuses to launch a provider probe", async () =>
  withSelection(
    async (input) => {
      let launched = false;
      const result = await collectProviderReadiness({
        ...input,
        discover: async () => {
          launched = true;
          return live();
        },
      });
      assert.equal(launched, false);
      assert.equal(result.provider_account.status, "failed");
    },
    { ...selection, company_id: "00000000-0000-0000-0000-000000000001" },
  ));
test("provider errors do not expose diagnostics or credentials", async () =>
  withSelection(async (input) => {
    const result = await collectProviderReadiness({
      ...input,
      discover: async () => {
        throw new Error("private-access-token");
      },
    });
    assert.equal(result.model_access.status, "unknown");
    assert.doesNotMatch(JSON.stringify(result), /private-access-token/);
  }));
test("live app-server protocol refreshes identity, paginates models and joins its child", async () => {
  const home = await mkdtemp(resolve(tmpdir(), "provider-protocol-"));
  try {
    const executable = resolve(home, "codex"),
      stopped = resolve(home, "stopped");
    // Keep the fixture alive after stdin EOF so it must handle SIGTERM before exiting.
    await writeFile(
      executable,
      `#!${process.execPath}\nconst fs=require('node:fs');\nconst readline=require('node:readline');\nsetInterval(()=>{},1000);\nprocess.on('SIGTERM',()=>{fs.writeFileSync(${JSON.stringify(stopped)},'joined');process.exit(0)});\nreadline.createInterface({input:process.stdin}).on('line',line=>{\nconst f=JSON.parse(line);if(!f.id)return;\nif(process.env.HSM_PRINCIPAL_TOKEN)throw new Error('Company credential leaked');\nlet result={};\nif(f.method==='account/read'){if(f.params.refreshToken!==true)throw new Error('No refresh');result={account:{type:'chatgpt',email:'owner@example.com'}};}\nif(f.method==='account/rateLimits/read')result={rateLimits:{primary:{usedPercent:45}}};\nif(f.method==='model/list')result=f.params.cursor?{data:[{model:'second'}],nextCursor:null}:{data:[{model:'first'}],nextCursor:'next'};\nconsole.log(JSON.stringify({id:f.id,result}));\n});\n`,
      { mode: 0o700 },
    );
    const spawnProvider = (selected, argv, options) => {
      assert.equal(selected, executable);
      assert.deepEqual(argv, ["app-server"]);
      assert.equal(options.env.HOME, home);
      assert.equal(options.env.PATH, dirname(process.execPath));
      assert.equal(options.env.HSM_PRINCIPAL_TOKEN, undefined);
      assert.equal(options.env.OPENAI_API_KEY, undefined);
      return spawn(process.execPath, [executable, ...argv], options);
    };
    const result = await discoverCodex(
      {
        HOME: home,
        CODEX_EXECUTABLE: executable,
        PATH: dirname(process.execPath),
        HSM_PRINCIPAL_TOKEN: "must-not-reach-provider",
        OPENAI_API_KEY: "must-not-reach-provider",
      },
      spawnProvider,
      { timeoutMs: 5000 },
    );
    assert.deepEqual(
      result.models.map((model) => model.model),
      ["first", "second"],
    );
    assert.equal(result.identity.account.email, "owner@example.com");
    assert.equal(await readFile(stopped, "utf8"), "joined");
  } finally {
    await rm(home, { recursive: true, force: true });
  }
});

test(
  "a silent provider fails at the five-second deadline and joins its real child",
  { timeout: 10000 },
  async () => {
    const home = await mkdtemp(resolve(tmpdir(), "provider-timeout-"));
    try {
      const executable = resolve(home, "codex"),
        stopped = resolve(home, "stopped");
      await writeFile(
        executable,
        `const fs=require('node:fs');\nprocess.on('SIGTERM',()=>{fs.writeFileSync(${JSON.stringify(stopped)},'joined');process.exit(0)});\nprocess.stdin.resume();setInterval(()=>{},1000);\n`,
        { mode: 0o700 },
      );
      const spawnProvider = (_selected, argv, options) =>
        spawn(process.execPath, [executable, ...argv], options);
      const started = Date.now();
      await assert.rejects(
        discoverCodex(
          { HOME: home, CODEX_EXECUTABLE: executable, PATH: dirname(process.execPath) },
          spawnProvider,
          { timeoutMs: 5000 },
        ),
        /preflight unavailable/,
      );
      assert(
        Date.now() - started >= 4900 && Date.now() - started < 8000,
        "the explicit fixture deadline must stay bounded",
      );
      assert.equal(await readFile(stopped, "utf8"), "joined");
    } finally {
      await rm(home, { recursive: true, force: true });
    }
  },
);

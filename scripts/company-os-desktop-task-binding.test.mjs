import test from "node:test";
import { tmpdir } from "node:os";
import assert from "node:assert/strict";
import { generateKeyPairSync, randomUUID, sign } from "node:crypto";
import { mkdtemp, mkdir, writeFile, rm } from "node:fs/promises";
import { spawn } from "node:child_process";
import { existsSync, lstatSync } from "node:fs";
import { join, resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const cache = join(root, "target/company-os-commands");
const runner = resolve(
  process.env.HSM_COMMAND_RUNNER_EXECUTABLE || join(cache, "debug/company-os-command-runner"),
);
const compiled =
  existsSync(runner) && runner.startsWith(cache + "/") && !lstatSync(runner).isSymbolicLink();

async function runBroker(env) {
  const child = spawn(
    "/bin/bash",
    [join(root, "scripts/provider-broker-implementation"), "--mcp"],
    { env, detached: process.platform !== "win32", stdio: ["pipe", "pipe", "pipe"] },
  );
  let stdout = "",
    stderr = "",
    timedOut = false,
    forced;
  const kill = (signal) => {
    try {
      if (process.platform === "win32") child.kill(signal);
      else process.kill(-child.pid, signal);
    } catch (error) {
      if (error.code !== "ESRCH") throw error;
    }
  };
  const done = new Promise((resolveDone, reject) => {
    child.once("error", reject);
    child.once("close", (status, signal) => resolveDone({ status, signal }));
  });
  child.stdout.on("data", (chunk) => {
    stdout += chunk;
  });
  child.stderr.on("data", (chunk) => {
    stderr += chunk;
  });
  child.stdin.on("error", () => {});
  // The declared external MCP fixture is a native shell, not a temporary shebang executable.
  child.stdin.end('printf "%s\\n" "$HSM_COMPANY_OS_BINDING_FILE"\n');
  const deadline = setTimeout(() => {
    timedOut = true;
    kill("SIGTERM");
    forced = setTimeout(() => kill("SIGKILL"), 500);
  }, 5000);
  try {
    const outcome = await done;
    return { ...outcome, stdout, stderr, timedOut };
  } finally {
    clearTimeout(deadline);
    clearTimeout(forced);
  }
}
test(
  "broker MCP uses the device task binding and refuses a contradictory origin hint",
  {
    timeout: 30000,
    skip:
      !compiled && "compiled candidate command-runner cache required; this test never starts Cargo",
  },
  async () => {
    const home = await mkdtemp(join(tmpdir(), "zeron-broker-binding-"));
    try {
      const auth = join(home, ".hsmii");
      await mkdir(join(auth, "company-os-desktop-agents"), { recursive: true, mode: 0o700 });
      const company = randomUUID(),
        principal = "zeron-desktop-0123456789abcdef0123",
        run = randomUUID();
      const human = join(home, "human.env"),
        worker = join(auth, "company-os-desktop-agents", `${company}.env`),
        bearer = join(auth, "company-os-api.bearer");
      await writeFile(human, `HSM_COMPANY_ID=${company}\nHSM_PRINCIPAL_TOKEN=human-secret\n`, {
        mode: 0o600,
      });
      await writeFile(
        worker,
        `HSM_COMPANY_ID=${company}\nHSM_PRINCIPAL_TOKEN=task-secret\nHSM_PRINCIPAL=${principal}\n`,
        { mode: 0o600 },
      );
      await writeFile(bearer, "transport-secret", { mode: 0o600 });
      const peer = "/bin/bash";
      const envFile = join(home, "empty.env");
      await writeFile(envFile, "", { mode: 0o600 });
      const { privateKey, publicKey } = generateKeyPairSync("ed25519");
      const now = Math.floor(Date.now() / 1000),
        model = "openrouter/openrouter/free";
      const claims = {
        schema: "hsm.company_os.run_capability_grant.v1",
        grant_id: randomUUID(),
        company_id: company,
        principal,
        role: "worker",
        run_id: run,
        provider: "omp",
        model,
        scopes: ["company_os:tasks"],
        mcp_tools: ["company_os_health"],
        workspace_roots: [root],
        command_prefixes: [],
        egress_domains: [],
        native_tools: [],
        allow_subagents: false,
        risk_ceiling: 0.5,
        issued_at_unix: now,
        expires_at_unix: now + 300,
        delegable: false,
      };
      const payload = Buffer.from(JSON.stringify(claims)),
        signature = sign(
          null,
          Buffer.concat([Buffer.from("hsm.company_os.run_capability_grant.v1\0"), payload]),
          privateKey,
        ).toString("base64url");
      const env = {
        PATH: process.env.PATH,
        HSM_COMMAND_RUNNER_EXECUTABLE: runner,
        HOME: home,
        HSM_COMPANY_OS_AUTH_HOME: auth,
        HSM_COMPANY_OS_BINDING_FILE: human,
        HSM_COMPANY_API_BEARER_FILE: bearer,
        HSM_COMMAND_RECEIPT_DIR: join(home, "receipts"),
        COMPANY_OS_BROKER_ENV_FILE: envFile,
        COMPANY_OS_BROKER_MCP_SERVER_EXECUTABLE: peer,
        COMPANY_OS_BROKER_PROVIDER: "omp",
        COMPANY_OS_BROKER_COMPANY_ID: company,
        COMPANY_OS_BROKER_PRINCIPAL: principal,
        COMPANY_OS_BROKER_SCOPES: "company_os:tasks",
        COMPANY_OS_BROKER_RUN_ID: run,
        COMPANY_OS_BROKER_MODEL: model,
        COMPANY_OS_BROKER_HOST_MODEL_BINDING_SCHEMA: "hsm.company_os.host_model_binding.v1",
        COMPANY_OS_BROKER_HOST_MODEL_BINDING_PROVIDER: "omp",
        COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL: model,
        COMPANY_OS_BROKER_HOST_MODEL_BINDING_SOURCE: "zeron_selected",
        COMPANY_OS_BROKER_HOST_MODEL_BINDING_AUTHORITY: "zeron",
        COMPANY_OS_BROKER_HOST_MODEL_BINDING_REFERENCE: run,
        COMPANY_OS_BROKER_HOST_MODEL_BINDING_FALLBACK_POLICY: "deny",
        COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL: model,
        COMPANY_OS_BROKER_RUN_GRANT: payload.toString("base64url"),
        COMPANY_OS_BROKER_RUN_GRANT_SIGNATURE: signature,
        HSM_RUN_CAPABILITY_VERIFYING_KEY:
          "base64:" +
          publicKey.export({ type: "spki", format: "der" }).subarray(-32).toString("base64"),
        COMPANY_OS_BROKER_DESKTOP_AGENT_PRINCIPAL: principal,
        CARGO_HOME: process.env.CARGO_HOME || join(process.env.HOME, ".cargo"),
        RUSTUP_HOME: process.env.RUSTUP_HOME || join(process.env.HOME, ".rustup"),
      };
      const invoke = async () => {
        const result = await runBroker(env);
        assert.equal(result.timedOut, false, "owned broker exceeded its five-second startup bound");
        return result;
      };
      let r = await invoke();
      assert.equal(r.status, 0, r.stderr);
      assert.equal(
        r.stdout.trim(),
        worker,
        "sidecar must use its admitted worker rather than selected human credential",
      );
      env.COMPANY_OS_BROKER_DESKTOP_AGENT_PRINCIPAL = "different-worker";
      r = await invoke();
      assert.notEqual(r.status, 0, "a provider cannot redirect its admitted identity");
      assert.equal(r.stdout, "");
      env.COMPANY_OS_BROKER_DESKTOP_AGENT_PRINCIPAL = "";
      r = await invoke();
      assert.notEqual(
        r.status,
        0,
        "an empty desktop marker cannot restore the selected human credential",
      );
      assert.equal(r.stdout, "");
      delete env.COMPANY_OS_BROKER_DESKTOP_AGENT_PRINCIPAL;
      r = await invoke();
      assert.equal(r.status, 0, r.stderr);
      assert.equal(
        r.stdout.trim(),
        human,
        "existing agent sessions retain their protected binding path",
      );
    } finally {
      await rm(home, { recursive: true, force: true });
    }
  },
);

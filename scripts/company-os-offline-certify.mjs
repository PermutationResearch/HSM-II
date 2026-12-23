// Run via scripts/company-os-offline.sh --certify with PostgreSQL 16 on PATH,
// OLLAMA_MODEL set to an installed model and the API executable built with
// bash scripts/cargo-reliable.sh build --locked --offline --example application_kernel_chat_test_server.
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { randomBytes, randomUUID } from "node:crypto";
import { once } from "node:events";
import {
  access,
  cp,
  mkdtemp,
  readFile,
  readdir,
  rm,
  symlink,
  writeFile,
  mkdir,
} from "node:fs/promises";
import { connect, createServer } from "node:net";
import path from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { browserTurn } from "./company-os-offline-browser.mjs";

const root = path.resolve(import.meta.dirname, "..");
const consoleRoot = path.join(root, "web/company-console");
const target = process.env.HSM_CARGO_TARGET_DIR || path.join(root, "target");
const apiBinary = path.resolve(target, "debug/examples/application_kernel_chat_test_server");
const model = process.env.HSM_AGENT_CHAT_MODEL || process.env.OLLAMA_MODEL;
assert.equal(
  process.env.HSM_COMPANY_OS_OFFLINE,
  "1",
  "Run through company-os-offline.sh --certify",
);
assert.ok(model && !/cloud|:free/i.test(model), "Set OLLAMA_MODEL to an installed local model");

async function denyExternal() {
  // TEST-NET-1 is reserved for documentation. A timeout or an unreachable
  // destination does not demonstrate an enforced network boundary.
  const probe = connect({ host: "192.0.2.1", port: 443 });
  try {
    await assert.rejects(
      once(probe, "connect", { signal: AbortSignal.timeout(3000) }),
      (error) => ["EPERM", "EACCES"].includes(error.code),
      "network policy did not deny external TCP",
    );
  } finally {
    probe.destroy();
  }
}

async function port() {
  const server = createServer();
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const value = server.address().port;
  await new Promise((resolve) => server.close(resolve));
  return value;
}

const processes = [];
function start(name, command, args, env, cwd) {
  const child = spawn(command, args, {
    env,
    cwd,
    detached: true,
    stdio: ["ignore", "pipe", "pipe"],
  });
  const item = {
    name,
    child,
    log: "",
    closed: new Promise((resolve) => child.once("close", resolve)),
  };
  child.on("error", (error) => {
    item.failure = error.code;
  });
  for (const stream of [child.stderr, child.stdout]) {
    stream.on("data", (chunk) => {
      item.log = (item.log + chunk).slice(-64000);
    });
  }
  processes.push(item);
  return item;
}
async function stop({ child, closed }) {
  if (!child.pid || child.exitCode !== null || child.signalCode) return;
  const signal = (name) => {
    try {
      process.kill(-child.pid, name);
    } catch (e) {
      if (e.code !== "ESRCH") throw e;
    }
  };
  signal("SIGTERM");
  const timer = setTimeout(() => signal("SIGKILL"), 8000);
  try {
    await closed;
  } finally {
    clearTimeout(timer);
  }
}
async function ready(item, probe) {
  const deadline = Date.now() + 120000;
  while (Date.now() < deadline) {
    if (item.failure || item.child.exitCode !== null || item.child.signalCode) {
      throw new Error(
        item.name +
          " stopped during startup: " +
          (item.failure || item.child.exitCode || item.child.signalCode),
      );
    }
    try {
      const result = await probe();
      if (result) return result;
    } catch (error) {
      if (
        error.code !== "ENOENT" &&
        error.cause?.code !== "ECONNREFUSED" &&
        error.name !== "TimeoutError"
      )
        throw error;
    }
    await sleep(250);
  }
  throw new Error(item.name + " startup timed out");
}

function run(cmd, args, env, input) {
  return execFileSync(cmd, args, {
    env,
    encoding: "utf8",
    timeout: 120000,
    stdio: ["pipe", "pipe", "pipe"],
    input,
  }).trim();
}

async function database(work, env) {
  const data = path.join(work, "data");
  run(
    "initdb",
    [
      "-D",
      data,
      "-U",
      "postgres",
      "--auth-local=trust",
      "--auth-host=reject",
      "--locale=C",
      "-E",
      "UTF8",
    ],
    env,
  );
  const pg = start(
    "postgres",
    "postgres",
    [
      "-D",
      data,
      "-k",
      work,
      "-c",
      "listen_addresses=",
      "-c",
      "fsync=off",
      "-c",
      "synchronous_commit=off",
    ],
    env,
    work,
  );
  await ready(pg, async () => {
    await access(path.join(work, ".s.PGSQL.5432"));
    return pg.log.includes("ready to accept connections");
  });
  const db = "_sqlx_test_offline";
  run("createdb", [db], env);
  const statements = [];
  const migrations = path.join(root, "migrations");
  for (const file of (await readdir(migrations)).sort()) {
    if (!/^\d+_.*\.sql$/.test(file) || file.endsWith(".down.sql")) continue;
    const sql = await readFile(path.join(migrations, file), "utf8");
    statements.push(sql.startsWith("-- no-transaction") ? sql : "BEGIN;\n" + sql + "\nCOMMIT;");
  }
  run("psql", ["-Xq", "-v", "ON_ERROR_STOP=1", "-d", db], env, statements.join("\n"));
  return db;
}

async function provision(base, env) {
  const headers = {
    authorization: "Bearer " + env.HSM_COMPANY_API_BEARER_TOKEN,
    "content-type": "application/json",
  };
  async function post(route, body) {
    const response = await fetch(base + route, {
      method: "POST",
      headers: { ...headers, "idempotency-key": randomUUID() },
      body: JSON.stringify(body),
      signal: AbortSignal.timeout(30000),
    });
    const value = await response.json();
    if (!response.ok)
      throw new Error(
        route +
          " HTTP " +
          response.status +
          " " +
          String(value.code || value.error || "").slice(0, 160),
      );
    return value;
  }
  const created = await post("/api/company/companies", {
    slug: "offline-workshop",
    display_name: "Offline workshop",
    lifecycle: "fixture",
  });
  const companyId = created.company.id;
  const principal = created.bootstrap.governance.principal_token;
  assert.ok(principal);
  headers["x-hsm-principal-token"] = principal;
  headers["x-hsm-principal-company-id"] = companyId;
  const company = "/api/company/companies/" + companyId;
  await post(company + "/models/adopt", { model_id: model, adopted_by: "owner", force: true });
  const persona = "owner";
  const { task } = await post(company + "/tasks", {
    title: "Check offline availability",
    owner_persona: persona,
  });
  return { companyId, taskId: task.id, principal, persona };
}

async function startConsole(work, env, api) {
  const snapshot = path.join(work, "console");
  await cp(consoleRoot, snapshot, {
    recursive: true,
    filter: (source) => {
      const name = path.basename(source);
      return (
        !["node_modules", ".next", ".git", "test-results", "playwright-report"].includes(name) &&
        !name.startsWith(".env")
      );
    },
  });
  await symlink(path.join(consoleRoot, "node_modules"), path.join(snapshot, "node_modules"), "dir");
  const httpPort = String(await port());
  const base = "http://127.0.0.1:" + httpPort;
  const operator = randomUUID();
  const next = start(
    "Next",
    process.execPath,
    [
      path.join(snapshot, "node_modules/next/dist/bin/next"),
      "dev",
      "--webpack",
      "--hostname",
      "127.0.0.1",
      "--port",
      httpPort,
    ],
    {
      ...env,
      NODE_ENV: "development",
      OPERATOR_SECRET: operator,
      HSM_CONSOLE_URL: api,
      HSM_COMPANY_CONSOLE_PORT: httpPort,
      HSM_DEVICE_IDENTITY_BACKEND: "file",
    },
    snapshot,
  );
  await ready(
    next,
    async () =>
      (
        await fetch(base + "/api/operator-session", {
          headers: { authorization: "Bearer " + operator },
          signal: AbortSignal.timeout(10000),
        })
      ).ok,
  );
  return { base, operator };
}

async function certify(work) {
  const models = process.env.OLLAMA_MODELS || path.join(process.env.HOME, ".ollama/models");
  const ollamaUrl = "http://127.0.0.1:" + (await port());
  const key = () => "base64:" + randomBytes(32).toString("base64");
  const env = {
    PATH: process.env.PATH,
    LANG: "en_US.UTF-8",
    HOME: work,
    TMPDIR: work + "/",
    PGHOST: work,
    PGUSER: "postgres",
    PGDATABASE: "postgres",
    PGPORT: "5432",
    OLLAMA_HOST: ollamaUrl,
    OLLAMA_URL: ollamaUrl,
    OLLAMA_MODELS: models,
    OLLAMA_NO_CLOUD: "1",
    OLLAMA_NOPRUNE: "1",
    OLLAMA_NUM_PARALLEL: "1",
    OLLAMA_MODEL: model,
    HSM_AGENT_CHAT_MODEL: model,
    DEFAULT_LLM_MODEL: model,
    HSM_WORKER_LLM_MODEL: model,
    // This isolated Ollama instance has no per-token provider charge.
    HSM_LLM_PRICE_PER_1K_OUTPUT_TOKENS_USD: "0",
    HSM_AGENT_CHAT_PROVIDER: "ollama",
    HSM_LLM_PROVIDER_ORDER: "ollama",
    HSM_COMPANY_OS_OFFLINE: "1",
    HSM_COMPANY_OS_IGNORE_ENV_FILES: "1",
    HSM_OPENROUTER_STACK: "0",
    NEXT_TELEMETRY_DISABLED: "1",
    HSM_COMPANY_API_BEARER_TOKEN: randomBytes(32).toString("hex"),
    HSM_COMPANY_CREDENTIALS_KEY: key(),
    HSM_COMPANY_CREDENTIALS_KEY_ID: "offline-proof",
    HSM_RUN_CAPABILITY_SIGNING_KEY: key(),
    HSM_COMPANY_OS_AUTH_HOME: path.join(work, "auth"),
    HSMII_HOME: work,
    RUST_MIN_STACK: "16777216",
  };
  const db = await database(work, env);
  console.log("Private tenant database migrated");
  const ollama = start("Ollama", "ollama", ["serve"], env, work);
  await ready(
    ollama,
    async () => (await fetch(ollamaUrl + "/api/version", { signal: AbortSignal.timeout(2000) })).ok,
  );
  const catalog = await (await fetch(ollamaUrl + "/api/tags")).json();
  assert.ok(
    catalog.models.some((m) => m.name === model),
    "Model is not installed in the local Ollama store",
  );
  const warm = await fetch(ollamaUrl + "/api/generate", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ model, prompt: "", stream: false, keep_alive: "10m" }),
    signal: AbortSignal.timeout(120000),
  });
  assert.ok(warm.ok && (await warm.json()).done, "Could not load the offline model");
  ollama.log = "";
  const handoff = path.join(work, "handoff.json");
  const readyPath = path.join(work, "server.json");
  const home = path.join(work, "workspace");
  await mkdir(home);
  await writeFile(
    handoff,
    JSON.stringify({
      database_url: "postgresql://postgres@localhost/" + db + "?host=" + work,
      home,
      ready_path: readyPath,
    }),
    { mode: 0o600 },
  );
  const rust = start(
    "Company OS",
    apiBinary,
    [],
    { ...env, HSM_APPLICATION_CHILD_SERVER_MODE: "1", HSM_APPLICATION_CHILD_SERVER_FILE: handoff },
    root,
  );
  const api = await ready(rust, async () => JSON.parse(await readFile(readyPath, "utf8")));
  const tenant = await provision(api.base, env);
  console.log("Local model adopted and task created");
  const next = await startConsole(work, env, api.base);
  console.log("Private Next console ready");
  const marker = "LOCAL" + randomBytes(3).toString("hex").toUpperCase();
  const result = await browserTurn({ ...next, ...tenant, model, marker });
  assert.equal(result.provider, "ollama");
  assert.equal(result.model, model);
  const receipts = JSON.parse(
    run(
      "psql",
      ["-XAt", "-v", "ON_ERROR_STOP=1", "-d", db, "-v", "cid=" + tenant.companyId],
      env,
      "SELECT coalesce(json_agg(json_build_object('id',id,'status',status,'model',meta->>'effective_model','provider',meta->>'provider')),'[]') FROM agent_runs WHERE company_id=:'cid' AND meta->>'surface'='company_runtime_chat';",
    ),
  );
  if (!receipts.length || receipts.some((r) => r.status !== "success"))
    console.error("Unexpected runtime receipts", receipts);
  assert.ok(
    receipts.length > 0 &&
      receipts.every((r) => r.status === "success" && r.model === model && r.provider === "ollama"),
    "Missing or mismatched Company OS runtime receipt",
  );
  assert.match(
    ollama.log,
    /200\s+\|.*POST\s+"\/(api\/(chat|generate)|v1\/chat\/completions)"/,
    "No local model request",
  );
  console.log(
    JSON.stringify({
      external: "denied",
      browser: "verified",
      provider: "ollama",
      model,
      receipts,
    }),
  );
}

await access(apiBinary).catch(() => {
  throw new Error(
    "Build the local API first with bash scripts/cargo-reliable.sh build --locked --offline --example application_kernel_chat_test_server",
  );
});
await denyExternal();
console.log("External TCP denied by the operating system");
const work = await mkdtemp("/private/tmp/hsm-offline-");
try {
  await certify(work);
} catch (error) {
  for (const item of processes) {
    const issues = item.log
      .split("\n")
      .filter((line) => /\berror\b|panic|denied|failed|invalid|HTTP.* [45]\d\d/i.test(line));
    for (const line of issues.slice(-3))
      console.error(
        item.name,
        line
          .replace(/(token|secret|key|authorization).*/i, "[redacted]")
          .replace(/model=\S+/g, "model=[local]")
          .slice(0, 260),
      );
  }
  console.error(error.message.slice(0, 300));
  process.exitCode = 1;
} finally {
  for (const item of processes.reverse()) await stop(item);
  await rm(work, { recursive: true, force: true });
}

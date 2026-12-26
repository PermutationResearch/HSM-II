// All database writes occur on a cluster this process initialized and started.
import { createHash, randomBytes, randomInt } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { spawnSync } from "node:child_process";

// Read the pinned tree independently of the candidate checkout. Git frames each
// blob with a byte count and a trailing LF, even for empty or non-UTF-8 content.
export function readBaselineMigrations(checkout, base, rows) {
  if (!rows.length) return [];
  const refs = rows.map(({ name }) => `${base}:migrations/${name}`);
  const options = { cwd: checkout, maxBuffer: 32 * 1024 * 1024 };
  const { stdout, status, error } = spawnSync(
    "git",
    ["cat-file", "--batch=%(objecttype) %(objectsize)"],
    {
      ...options,
      input: refs.join("\n") + "\n",
    },
  );
  // Keep the old per-file limit if the combined response exceeds it.
  if (error?.code === "ENOBUFS") {
    return refs.map((ref, i) => {
      const result = spawnSync("git", ["show", ref], options);
      if (result.error || result.status !== 0)
        throw new Error(`cannot read baseline migration ${rows[i].name}`);
      return result.stdout;
    });
  }
  if (error || status !== 0) throw new Error(`cannot read baseline migrations from ${base}`);
  let offset = 0;
  return rows.map(({ name }) => {
    const lf = stdout.indexOf(10, offset);
    const header = lf < 0 ? null : /^blob (\d+)$/.exec(stdout.toString("utf8", offset, lf));
    const end = lf + 1 + Number(header?.[1]);
    if (!header || stdout[end] !== 10) throw new Error(`cannot read baseline migration ${name}`);
    offset = end + 1;
    return stdout.subarray(lf + 1, end);
  });
}

function postgresBin() {
  const candidates = [
    process.env.HSM_TEST_PG_BIN,
    "/opt/homebrew/opt/postgresql@16/bin",
    "/usr/local/opt/postgresql@16/bin",
    "/usr/lib/postgresql/16/bin",
    ...(process.env.PATH ?? "").split(":"),
  ].filter(Boolean);
  const dir = candidates.find((path) =>
    ["initdb", "pg_ctl", "psql", "createdb"].every((binary) => existsSync(join(path, binary))),
  );
  if (!dir)
    throw new Error(
      "PostgreSQL tools missing: set HSM_TEST_PG_BIN to a PostgreSQL 16+ bin directory (with pgvector for Company OS)",
    );
  return dir;
}

export async function verifyPostgres({ checkout, out, manifest, checks, gate, assertUnchanged }) {
  const pg = postgresBin();
  const work = mkdtempSync("/tmp/cos-integration-pg-");
  const data = join(work, "data");
  const sockets = join(work, "socket");
  const logs = join(out, `logs-${Date.now()}-${randomBytes(4).toString("hex")}`);
  mkdirSync(logs, { mode: 0o700 });
  mkdirSync(sockets, { mode: 0o700 });
  const port = randomInt(50000, 65000);
  const apiPort = randomInt(20000, 30000);
  const consolePort = randomInt(30000, 40000);
  const passwords = Object.fromEntries(
    ["MIGRATION", "RUNTIME", "EXECUTOR", "RECONCILER", "READONLY", "VCS_BROKER"].map((lane) => [
      lane,
      randomBytes(24).toString("hex"),
    ]),
  );
  const adminPassword = randomBytes(24).toString("hex");
  const secrets = [...Object.values(passwords), adminPassword];
  const redact = (text) =>
    secrets.reduce((value, secret) => value.replaceAll(secret, "<redacted>"), text);
  // No ambient database URL, service config, token, or application secret.
  const env = {};
  for (const key of ["PATH", "HOME", "USER", "LOGNAME", "TMPDIR", "LANG", "LC_ALL", "SYSTEMROOT"]) {
    if (process.env[key]) env[key] = process.env[key];
  }
  // Without any locale, macOS makes the postmaster multithreaded and it refuses to start.
  if (!env.LC_ALL && !env.LANG) env.LC_ALL = "C";
  env.PATH = `${pg}:${env.PATH ?? ""}`;
  env.PGHOST = sockets;
  env.PGPORT = String(port);
  env.PGUSER = "integration_admin";
  env.PGCONNECT_TIMEOUT = "5";
  const url = (login, password, database) =>
    `postgresql://${login}:${password}@127.0.0.1:${port}/${database}`;
  let started = false;
  let sequence = 0;
  function execute(name, argv, options = {}) {
    const log = join(logs, `${String(++sequence).padStart(2, "0")}.log`);
    const result = spawnSync(argv[0], argv.slice(1), {
      cwd: checkout,
      env,
      encoding: "utf8",
      maxBuffer: 32 * 1024 * 1024,
      timeout: 600000,
      ...options,
    });
    const output = redact(
      `${result.stdout ?? ""}${result.stderr ?? ""}${result.error?.message ?? ""}`,
    );
    writeFileSync(log, output, { mode: 0o600 });
    const passed = !result.error && result.status === 0;
    gate({ name, status: passed ? "passed" : "failed", log, exit_code: result.status });
    console.error(`integration: ${name}: ${passed ? "passed" : "failed"}`);
    if (!passed)
      throw new Error(
        `${name} failed${result.signal ? ` (${result.signal})` : ""}: ${output.slice(-5000)}\nLog: ${log}`,
      );
    return result.stdout;
  }
  const psql = (name, database, sql, login = "integration_admin") =>
    execute(name, [join(pg, "psql"), "-Xq", "-v", "ON_ERROR_STOP=1", "-U", login, "-d", database], {
      input: sql,
    });
  function cleanup() {
    if (started || existsSync(join(data, "postmaster.pid"))) {
      execute("temporary cluster cleanup", [
        join(pg, "pg_ctl"),
        "-D",
        data,
        "-m",
        "immediate",
        "-w",
        "stop",
      ]);
      started = false;
    }
    if (existsSync(join(work, "postgres.log")))
      writeFileSync(
        join(logs, "postgres.log"),
        redact(readFileSync(join(work, "postgres.log"), "utf8")),
        { mode: 0o600 },
      );
    rmSync(work, { recursive: true, force: true });
  }
  const onSignal = () => {
    try {
      cleanup();
    } finally {
      process.exit(130);
    }
  };
  process.once("SIGINT", onSignal);
  process.once("SIGTERM", onSignal);
  try {
    const passwordFile = join(work, "admin-password");
    writeFileSync(passwordFile, adminPassword, { mode: 0o600 });
    execute("initialize temporary cluster", [
      join(pg, "initdb"),
      "-D",
      data,
      "-U",
      "integration_admin",
      "--no-locale",
      "--encoding=UTF8",
      "--auth-local=trust",
      "--auth-host=scram-sha-256",
      `--pwfile=${passwordFile}`,
      "-c",
      "shared_memory_type=mmap",
      "-c",
      "dynamic_shared_memory_type=posix",
    ]);
    execute("start temporary cluster", [
      join(pg, "pg_ctl"),
      "-D",
      data,
      "-l",
      join(work, "postgres.log"),
      "-o",
      `-p ${port} -k ${sockets} -c listen_addresses=127.0.0.1 -c shared_memory_type=mmap`,
      "-w",
      "start",
    ]);
    started = true;

    const bootstrap = join(checkout, "infrastructure/docker/postgres-init/10-company-os-roles.sh");
    if (!existsSync(bootstrap)) throw new Error("candidate lacks the Company OS role bootstrap");
    function createDatabase(database) {
      execute(`create ${database}`, [join(pg, "createdb"), database]);
      const bootstrapEnv = {
        ...env,
        COMPANY_OS_SUPERUSER_URL: url("integration_admin", adminPassword, database),
      };
      for (const [lane, password] of Object.entries(passwords))
        bootstrapEnv[`COMPANY_OS_${lane}_PASSWORD`] = password;
      execute(`${database} role bootstrap`, ["bash", bootstrap], { env: bootstrapEnv });
      psql(
        `${database} ownership`,
        database,
        `
        ALTER DATABASE ${database} OWNER TO hsm_company_migration_owner;
        REVOKE CREATE ON SCHEMA public FROM PUBLIC;
        GRANT USAGE, CREATE ON SCHEMA public TO hsm_company_migration_owner, hsm_vcs_ledger_owner, hsm_review_ledger_owner;
        SET ROLE hsm_company_migration_owner;
        CREATE TABLE _sqlx_migrations (
          version BIGINT PRIMARY KEY, description TEXT NOT NULL,
          installed_on TIMESTAMPTZ NOT NULL DEFAULT now(), success BOOLEAN NOT NULL,
          checksum BYTEA NOT NULL, execution_time BIGINT NOT NULL
        );`,
      );
    }
    function apply(name, database, rows, baseline = false) {
      let sql = "SET ROLE hsm_company_migration_owner;\n";
      const blobs = baseline ? readBaselineMigrations(checkout, manifest.base, rows) : null;
      for (const [i, row] of rows.entries()) {
        const bytes = blobs ? blobs[i] : readFileSync(join(checkout, "migrations", row.name));
        const text = bytes.toString("utf8");
        if (createHash("sha384").update(bytes).digest("hex") !== row.checksum)
          throw new Error(`migration checksum changed: ${row.name}`);
        if (/^\s*\\/m.test(text))
          throw new Error(`psql meta commands are not allowed in migration ${row.name}`);
        const transactional = !text.startsWith("-- no-transaction");
        const description = row.name
          .replace(/^\d+__/, "")
          .replace(/\.sql$/, "")
          .replaceAll("_", " ")
          .replaceAll("'", "''");
        sql += `\n${transactional ? "BEGIN;" : ""}\n${text}\nINSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time) VALUES (${row.version},'${description}',true,decode('${row.checksum}','hex'),0);\n${transactional ? "COMMIT;" : ""}\n`;
      }
      psql(name, database, sql, "company_migration_login");
    }
    function laneEnv(database) {
      const result = {
        ...env,
        APP_ENV: "development",
        HSM_COMPANY_OS_IGNORE_ENV_FILES: "1",
        HSM_COMPANY_OS_AUTO_MIGRATE: "0",
        HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS: manifest.migrations
          .map((row) => row.version)
          .join(","),
        HSM_INTEGRATION_DATABASE_KIND: database === "integration_fresh" ? "fresh" : "upgrade",
        HSM_INTEGRATION_FIXTURE_PG_SOCKET: sockets,
        HSM_CONSOLE_PORT: String(apiPort),
        HSM_CONSOLE_URL: `http://127.0.0.1:${apiPort}`,
        HSM_COMPANY_CONSOLE_PORT: String(consolePort),
        HSM_COMPANY_CONSOLE_URL: `http://127.0.0.1:${consolePort}`,
        PGHOST: "127.0.0.1",
        PGUSER: "company_runtime_login",
        PGDATABASE: database,
        PGPASSWORD: passwords.RUNTIME,
      };
      const lanes = [
        ["HSM_COMPANY_OS_DATABASE_URL", "company_runtime_login", "RUNTIME"],
        ["HSM_COMPANY_OS_MIGRATION_DATABASE_URL", "company_migration_login", "MIGRATION"],
        ["HSM_COMPANY_OS_EXECUTOR_DATABASE_URL", "company_executor_login", "EXECUTOR"],
        ["HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL", "company_reconciler_login", "RECONCILER"],
        ["HSM_COMPANY_OS_READ_ONLY_DATABASE_URL", "company_readonly_login", "READONLY"],
      ];
      for (const [key, login, lane] of lanes) result[key] = url(login, passwords[lane], database);
      result.DATABASE_URL = result.HSM_COMPANY_OS_DATABASE_URL;
      return result;
    }
    function check(check, database) {
      assertUnchanged();
      execute(`${database} ${check.kind}: ${check.name}`, check.argv, {
        env: laneEnv(database),
        timeout: check.timeout_ms ?? 600000,
      });
      assertUnchanged();
    }
    createDatabase("integration_fresh");
    apply("fresh migrations", "integration_fresh", manifest.migrations);
    for (const entry of checks.filter((row) => row.kind === "build"))
      check(entry, "integration_fresh");
    for (const entry of checks.filter((row) => row.kind === "runtime"))
      check(entry, "integration_fresh");
    createDatabase("integration_upgrade");
    apply("baseline migrations", "integration_upgrade", manifest.baseline, true);
    const baselineVersions = new Set(manifest.baseline.map((row) => row.version));
    apply(
      "upgrade migrations",
      "integration_upgrade",
      manifest.migrations.filter((row) => !baselineVersions.has(row.version)),
    );
    for (const entry of checks.filter((row) => row.kind === "runtime"))
      check(entry, "integration_upgrade");
  } finally {
    try {
      cleanup();
    } finally {
      process.removeListener("SIGINT", onSignal);
      process.removeListener("SIGTERM", onSignal);
    }
  }
}

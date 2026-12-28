import { execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, readFileSync } from "node:fs";
import { join } from "node:path";

// Only a private Unix socket. Never inherit an operator's database or service.
export function ledger(t) {
  // The three CI fixtures each own a short-lived cluster. Keep their data
  // and socket off the hosted runner's busy installation disk.
  const root =
    process.platform === "linux" && process.env.RUNNER_ENVIRONMENT === "github-hosted"
      ? "/dev/shm"
      : "/tmp";
  const home = mkdtempSync(join(root, "hsm-feedback-"));
  const bin =
    process.env.HSM_TEST_PG_BIN ??
    (existsSync("/opt/homebrew/opt/postgresql@16/bin/initdb")
      ? "/opt/homebrew/opt/postgresql@16/bin"
      : execFileSync("pg_config", ["--bindir"], { encoding: "utf8" }).trim());
  const env = {
    HOME: home,
    PATH: bin + ":" + process.env.PATH,
    LC_ALL: "C",
    PGHOST: home,
    PGUSER: "feedback",
    PGDATABASE: "postgres",
  };
  const run = (tool, args, input) =>
    execFileSync(join(bin, tool), args, {
      env,
      input,
      encoding: "utf8",
      timeout: 20000,
      stdio: ["pipe", "pipe", "pipe"],
    });
  const data = join(home, "data");
  t.after(() => {
    if (existsSync(join(data, "postmaster.pid")))
      run("pg_ctl", ["-D", data, "-m", "fast", "-w", "stop"]);
    rmSync(home, { recursive: true, force: true });
  });
  run("initdb", ["-D", data, "-U", env.PGUSER, "-A", "trust", "-E", "UTF8", "--no-sync"]);
  run("pg_ctl", ["-D", data, "-l", join(home, "log"), "-o", "-h '' -k " + home, "-w", "start"]);
  const sql = (input) => run("psql", ["-XqAt", "-v", "ON_ERROR_STOP=1"], input);
  sql(`CREATE TABLE companies(id uuid PRIMARY KEY);
 CREATE TABLE tasks(company_id uuid,id uuid);
 CREATE TABLE goals(company_id uuid,id uuid);
 CREATE TABLE company_tool_execution_events(id uuid PRIMARY KEY,company_id uuid, execution_id uuid, aggregate_version bigint,snapshot jsonb,created_at timestamptz default now());
 CREATE FUNCTION app_current_company_id() RETURNS uuid LANGUAGE SQL STABLE AS $$ SELECT current_setting('app.current_company_id',true)::uuid $$;`);
  for (const file of [
    "20260912010000__company_decision_episodes",
    "20260914010000__company_decision_action_bindings",
  ])
    sql(readFileSync("migrations/" + file + ".sql", "utf8"));
  return { env, sql };
}
export const company = "00000000-0000-4000-8000-000000000001";
export function seed(sql, tenant = company) {
  sql(`INSERT INTO companies VALUES ('${tenant}');
 INSERT INTO company_decision_episodes(company_id,id,decision_key,dri_ref,open_document,open_digest,outcome_horizon_at,opened_at)
 VALUES ('${tenant}','${tenant}','dispatch','owner',jsonb_build_object('company_id','${tenant}','episode_id','${tenant}','dri_ref','owner','task_id',null,'goal_id',null,'opened_at',now(),'outcome_horizon_at',now()),'sha256:'||repeat('a',64),now(),now());
 INSERT INTO company_decision_episode_events(company_id,episode_id,sequence,event_kind,event_document,event_hash)
 VALUES ('${tenant}','${tenant}',1,'decision_resolved','{"kind":"decision_resolved"}','sha256:'||repeat('b',64));
 INSERT INTO company_tool_execution_events(id,company_id,execution_id,aggregate_version,snapshot)
 VALUES ('${tenant}','${tenant}','${tenant}',1,'{"status":"done","flow":{"governed_effect":{"state":"committed"}}}');
 INSERT INTO company_decision_execution_bindings(company_id,episode_id,id,source_kind,source_execution_id,source_event_id,source_version,source_status,source_document,bound_by)
 SELECT company_id,company_id,id,'tool_execution',execution_id,id,aggregate_version,'done',snapshot,'test' FROM company_tool_execution_events WHERE company_id='${tenant}';`);
}
export const settlement = `INSERT INTO company_decision_settlement_bindings(company_id,episode_id,execution_binding_id,source_event_id,source_version,disposition,evidence_document,bound_by)
 SELECT company_id,company_id,id,id,aggregate_version,'committed',snapshot,'test' FROM company_tool_execution_events WHERE company_id='${company}';`;
